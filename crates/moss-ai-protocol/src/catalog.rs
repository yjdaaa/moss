//! 纯数据 AI 供应商、协议线型与用途槽位唯一真源目录（Rank 0，零网络、零 I/O、零工作区依赖）。
//!
//! 设计原则（参考 `yetone/magpie` MIT 的“厂商纯数据表 × 封闭协议线型集合”拆分，严格守住 MOSS 安全红线）：
//! - **厂商与协议解耦**：每个厂商声明自身支持的封闭 `WireKind` 端点、区域、鉴权方案、密钥形态与模型发现模式；
//! - **零盲探、零双头喷密钥、零 URL 传 Key**：所有查询助手均为纯内存离线函数，绝不联网、绝不记录/回显 `raw_key`；
//! - **仓库真值 + 已核实官方预设**：基础厂商与本地引擎源自仓库真值（基线 `548535a2`）；第 7 批新增的主流 OpenAI 兼容云厂商
//!   （`deepseek` / `moonshot` / `zhipu` / `minimax` / `volcengine` / `xai` / `groq`）与 `siliconflow` `intl` 区域
//!   源自 `yetone/magpie`（`internal/provider/presets.go`，MIT 许可）当场核实的精确官方 HTTPS 端点，已全部剔除推广参数且 `keys_url` 统一置 `None`；
//!   不同历史文件间尚存的默认地址或准入漂移（待第 3 批收敛）在对应条目旁如实注明：
//!   1. DashScope 默认基础地址三处不一致：`registry.rs:64` 为 `https://dashscope.aliyuncs.com/compatible-mode/v1`，
//!      `frontend/src/aiProviders.js:28` / `laser-contracts/src/draw_ai.rs:162` 为裸域 `https://dashscope.aliyuncs.com`，
//!      `url.rs:13` / `moss-voice/src/models/presets.rs:23` / `frontend/src/voiceState/sections.js:88` 为 `https://maas.qianwenaiapi.com/api/v1`；
//!      本目录已按真实区域（`cn_beijing` / `cn_qianwen_maas` / `intl_singapore` / `token_plan`）如实收录；
//!   2. `LocalGateway` 总默认地址两处不一致：`registry.rs:66` 为 `http://127.0.0.1:3425/v1`（Magpie），
//!      `frontend/src/aiProviders.js:44` 为 `http://127.0.0.1:11434/v1`（Ollama）；
//!   3. `LocalGatewayPreset::CustomLoopback` 默认地址两处不一致：`registry.rs:90` 为 `http://127.0.0.1:8080/v1`，
//!      `frontend/src/aiProviders.js:82` 为 `http://127.0.0.1:1234/v1`；
//!   4. `voice_jev` 协议准入已收口为 `[openrouter, typesafe, local_gateway]`（与 `docs/developer/safety.md`、
//!      `docs/developer/api-contracts.md` 及前端对齐），由本模块 `slot_spec` / `validate_slot_admission` /
//!      `resolve_slot_effective_url` 提供唯一真源策略与端点解析。

use crate::image_gemini::gemini_generate_content_url;
use crate::registry::{
    AuthHeaderScheme, LocalGatewayPreset, ModelSlotKind, ProviderProtocolFamily,
    validate_gemini_model_id, validate_model_id,
};
use crate::ssrf::is_loopback_host;
use crate::url::{
    asr_full_url, chat_only_gateway_name, clean_scheme_and_whitespace, dashscope_api_base_url,
    dashscope_tts_url_for_model, gpt_sovits_tts_url, has_forbidden_secret_query,
    is_assemblyai_official_url, is_deepgram_official_url, is_edge_tts_official_wss_url,
    is_elevenlabs_official_https_url, is_fish_audio_official_https_url, is_openrouter_https_url,
    is_token_plan_host, is_typesafe_https_url, llm_base_url, raw_path_has_traversal, tts_full_url,
    validate_fish_audio_model, validate_http_audio_model, validate_provider_base_url,
    validate_whisper_endpoint, with_http_scheme, with_ws_scheme,
};
use serde::{Deserialize, Serialize};
use url::Url;

/// 目录快照结构版本。
pub const CATALOG_VERSION: u32 = 1;

/// 官方 OpenRouter 决策端点（唯一真源常量）。
const OPENROUTER_DECISIONS_URL: &str = "https://openrouter.ai/api/alpha/decisions";

/// 官方 TypeSafe System One 决策端点（唯一真源常量）。
pub const TYPESAFE_SYSTEMONE_URL: &str = "https://api.typesafe.ai/v1/systemone";
pub const TYPESAFE_MODELS_URL: &str = "https://api.typesafe.ai/v1/models";

/// 微软 Edge 在线朗读官方 WebSocket 端点（唯一真源常量）。
const EDGE_TTS_OFFICIAL_URL: &str =
    "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1";

/// Deepgram 流式识别官方端点（唯一真源常量）。
const DEEPGRAM_LISTEN_URL: &str = "wss://api.deepgram.com/v1/listen";

/// Deepgram Aura 朗读官方端点（唯一真源常量）。
const DEEPGRAM_SPEAK_URL: &str = "https://api.deepgram.com/v1/speak";

/// Fish Audio 语音合成官方端点（唯一真源常量）。
const FISH_AUDIO_TTS_URL: &str = "https://api.fish.audio/v1/tts";

/// ElevenLabs 官方接口根地址（唯一真源常量；音色 ID 由语音客户端拼在路径末段）。
const ELEVENLABS_API_URL: &str = "https://api.elevenlabs.io";

/// AssemblyAI v3 流式识别官方端点（唯一真源常量）。
const ASSEMBLYAI_STREAM_URL: &str = "wss://streaming.assemblyai.com/v3/ws";

/// 官方停用 Sarah 等旧预置音色的日期：2026-12-31（UTC 零点）。
const ELEVENLABS_PREMADE_VOICES_END_UNIX: u64 = 1_798_675_200;

/// ElevenLabs 默认音色。停用日之前用 Sarah，免费账号也能调；之后换成官方替换表里她的接替者 Talia，
/// 免费账号调不了 Talia（实测 HTTP 402），要在界面里另选音色。
pub fn elevenlabs_default_voice_id(now_unix_secs: u64) -> &'static str {
    if now_unix_secs < ELEVENLABS_PREMADE_VOICES_END_UNIX {
        "EXAVITQu4vr4xnSDxMaL"
    } else {
        "OZ0L6eISlOejga3XjDFt"
    }
}

/// 离线密钥前缀提示的最小输入长度（短于此长度不给出猜测建议）。
const MIN_KEY_PREFIX_INPUT_LEN: usize = 4;

/// 封闭协议线型集合（显式 `snake_case` 线名，避免 `OpenAi` / `DashScope` 被自动拆词）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WireKind {
    #[serde(rename = "openai_chat")]
    OpenAiChat,
    #[serde(rename = "openai_images")]
    OpenAiImages,
    #[serde(rename = "gemini_generate")]
    GeminiGenerate,
    #[serde(rename = "dashscope_async_image")]
    DashScopeAsyncImage,
    #[serde(rename = "openai_speech")]
    OpenAiSpeech,
    #[serde(rename = "openai_transcribe")]
    OpenAiTranscribe,
    #[serde(rename = "dashscope_tts")]
    DashScopeTts,
    #[serde(rename = "dashscope_asr")]
    DashScopeAsr,
    #[serde(rename = "doubao_asr_ws")]
    DoubaoAsrWs,
    #[serde(rename = "doubao_tts_ws")]
    DoubaoTtsWs,
    #[serde(rename = "edge_tts")]
    EdgeTts,
    #[serde(rename = "deepgram_asr_ws")]
    DeepgramAsrWs,
    #[serde(rename = "fish_tts")]
    FishTts,
    #[serde(rename = "deepgram_tts")]
    DeepgramTts,
    #[serde(rename = "elevenlabs_tts")]
    ElevenLabsTts,
    #[serde(rename = "assemblyai_asr_ws")]
    AssemblyAiAsrWs,
    #[serde(rename = "local_engine")]
    LocalEngine,
    #[serde(rename = "decide_openrouter")]
    DecideOpenRouter,
    #[serde(rename = "decide_systemone")]
    DecideSystemOne,
}

impl WireKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiImages => "openai_images",
            Self::GeminiGenerate => "gemini_generate",
            Self::DashScopeAsyncImage => "dashscope_async_image",
            Self::OpenAiSpeech => "openai_speech",
            Self::OpenAiTranscribe => "openai_transcribe",
            Self::DashScopeTts => "dashscope_tts",
            Self::DashScopeAsr => "dashscope_asr",
            Self::DoubaoAsrWs => "doubao_asr_ws",
            Self::DoubaoTtsWs => "doubao_tts_ws",
            Self::EdgeTts => "edge_tts",
            Self::DeepgramAsrWs => "deepgram_asr_ws",
            Self::FishTts => "fish_tts",
            Self::DeepgramTts => "deepgram_tts",
            Self::ElevenLabsTts => "elevenlabs_tts",
            Self::AssemblyAiAsrWs => "assemblyai_asr_ws",
            Self::LocalEngine => "local_engine",
            Self::DecideOpenRouter => "decide_openrouter",
            Self::DecideSystemOne => "decide_systemone",
        }
    }

    pub const fn is_websocket(self) -> bool {
        matches!(
            self,
            Self::DoubaoAsrWs
                | Self::DoubaoTtsWs
                | Self::EdgeTts
                | Self::DeepgramAsrWs
                | Self::AssemblyAiAsrWs
        )
    }
}

/// 全部协议线型清单（固定顺序，共 19 项）。
pub const ALL_WIRES: &[WireKind] = &[
    WireKind::OpenAiChat,
    WireKind::OpenAiImages,
    WireKind::GeminiGenerate,
    WireKind::DashScopeAsyncImage,
    WireKind::OpenAiSpeech,
    WireKind::OpenAiTranscribe,
    WireKind::DashScopeTts,
    WireKind::DashScopeAsr,
    WireKind::DoubaoAsrWs,
    WireKind::DoubaoTtsWs,
    WireKind::EdgeTts,
    WireKind::DeepgramAsrWs,
    WireKind::FishTts,
    WireKind::DeepgramTts,
    WireKind::ElevenLabsTts,
    WireKind::AssemblyAiAsrWs,
    WireKind::LocalEngine,
    WireKind::DecideOpenRouter,
    WireKind::DecideSystemOne,
];

/// 厂商所需的凭据形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyShape {
    #[serde(rename = "api_key")]
    ApiKey,
    #[serde(rename = "app_id_and_token")]
    AppIdAndToken,
    #[serde(rename = "none")]
    None,
}

/// 厂商模型目录发现方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelDiscoveryMode {
    #[serde(rename = "openai_models")]
    OpenAiModels,
    #[serde(rename = "magpie_models_with_image_kind")]
    MagpieModelsWithImageKind,
    #[serde(rename = "gemini_paged_models")]
    GeminiPagedModels,
    #[serde(rename = "ollama_tags")]
    OllamaTags,
    #[serde(rename = "static_list")]
    StaticList,
    #[serde(rename = "none")]
    None,
}

/// 单条「协议线型 → 基础端点地址」映射。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VendorEndpoint {
    pub wire: WireKind,
    pub base_url: &'static str,
}

/// 厂商下的单个区域 / 接入组。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VendorRegion {
    pub id: &'static str,
    pub label: &'static str,
    pub endpoints: &'static [VendorEndpoint],
    /// 同区域内除 `endpoints` 主域名外额外允许的已知官方/默认源站（如百炼国际 Qwen Cloud、Token Plan 多域或本机备选端口）。
    pub extra_allowed_origins: &'static [&'static str],
}

/// 厂商内置静态模型条目（用于无在线 `/models` 或上游 `/models` 漏报原生模型的场景）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct StaticModelSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub capabilities: &'static [&'static str],
}

/// 单个 AI 厂商或内置本地引擎的纯数据声明。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VendorSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub legacy_protocol: Option<ProviderProtocolFamily>,
    /// 密钥管理页面链接；为避免死链与推广参数风险，当前目录一律置 `None`（不虚构域名、不携带任何推广参数）。
    pub keys_url: Option<&'static str>,
    pub auth_scheme: Option<AuthHeaderScheme>,
    pub key_shape: KeyShape,
    pub key_prefix_hints: &'static [&'static str],
    pub discovery: ModelDiscoveryMode,
    pub official_only: bool,
    pub is_local: bool,
    pub gateway_preset: Option<LocalGatewayPreset>,
    pub regions: &'static [VendorRegion],
    pub static_models: &'static [StaticModelSpec],
}

/// 业务用途槽位上的安全与路由策略标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SlotPolicy {
    #[serde(rename = "official_or_loopback_only")]
    OfficialOrLoopbackOnly,
    #[serde(rename = "no_chat_only_gateway")]
    NoChatOnlyGateway,
    #[serde(rename = "no_token_plan_credential")]
    NoTokenPlanCredential,
    #[serde(rename = "no_fallback")]
    NoFallback,
    #[serde(rename = "supports_single_layer_fallback")]
    SupportsSingleLayerFallback,
}

/// 单个正交业务用途槽位的纯数据声明。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SlotSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub accepted_wires: &'static [WireKind],
    pub accepted_legacy_protocols: &'static [ProviderProtocolFamily],
    pub policies: &'static [SlotPolicy],
}

/// 面向只读 API（`GET /api/ai-providers/catalog`）与前端的完整离线目录快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CatalogSnapshot {
    pub version: u32,
    pub vendors: &'static [VendorSpec],
    pub slots: &'static [SlotSpec],
    pub wires: &'static [WireKind],
}

// ── 静态厂商表（仓库真值 + yetone/magpie MIT 已核实官方 HTTPS 端点） ─────────

const OPENROUTER_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（openrouter.ai）",
    endpoints: &[
        VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://openrouter.ai/api/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiImages,
            base_url: "https://openrouter.ai/api/v1",
        },
        VendorEndpoint {
            wire: WireKind::DecideOpenRouter,
            base_url: "https://openrouter.ai/api/alpha/decisions",
        },
    ],
    extra_allowed_origins: &[],
}];

const OPENROUTER_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "typesafe/jev-1.14",
        label: "OpenRouter · Jev 1.14（决策槽位）",
        capabilities: &[],
    },
    StaticModelSpec {
        id: "typesafe/jev-1.13",
        label: "OpenRouter · Jev 1.13（决策槽位）",
        capabilities: &[],
    },
];

const TYPESAFE_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方直连（api.typesafe.ai）",
    endpoints: &[
        // `registry.rs:62` 与 `frontend/src/aiProviders.js:20` 基础地址为 `https://api.typesafe.ai/v1`，
        // 决策请求拼接 `/systemone` 后即为 `laser-contracts/src/lib.rs:1302` 的 `TYPESAFE_SYSTEMONE_URL`。
        VendorEndpoint {
            wire: WireKind::DecideSystemOne,
            base_url: "https://api.typesafe.ai/v1",
        },
    ],
    extra_allowed_origins: &[],
}];

/// TypeSafe 决策预设，账本与语音设置共用同一版本顺序。
pub const TYPESAFE_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "jev-latest",
        label: "TypeSafe Jev 最新稳定版（仅决策槽位）",
        capabilities: &[],
    },
    StaticModelSpec {
        id: "jev-preview",
        label: "TypeSafe Jev 预览版（仅决策槽位）",
        capabilities: &[],
    },
    StaticModelSpec {
        id: "jev-1.16.0",
        label: "TypeSafe Jev 1.16.0 LTS（仅决策槽位）",
        capabilities: &[],
    },
    StaticModelSpec {
        id: "jev-1.14.0",
        label: "TypeSafe Jev 1.14.0（仅决策槽位）",
        capabilities: &[],
    },
    StaticModelSpec {
        id: "jev-1.13.0",
        label: "TypeSafe Jev 1.13.0（仅决策槽位）",
        capabilities: &[],
    },
];

const OPENAI_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（api.openai.com）",
    endpoints: &[
        VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://api.openai.com/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiImages,
            base_url: "https://api.openai.com/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiSpeech,
            base_url: "https://api.openai.com/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiTranscribe,
            base_url: "https://api.openai.com/v1",
        },
    ],
    extra_allowed_origins: &[],
}];

// 阿里云百炼 / 千问（基线 548535a2 存在三处默认地址分歧，待第 3 批收敛）：
// - `registry.rs:64`: `https://dashscope.aliyuncs.com/compatible-mode/v1`
// - `frontend/src/aiProviders.js:28` / `laser-contracts/src/draw_ai.rs:162`: `https://dashscope.aliyuncs.com`
// - `url.rs:13` / `moss-voice/src/models/presets.rs:23`: `https://maas.qianwenaiapi.com/api/v1`
// 注：按 `n240` (`url.rs:446`) 百炼不提供 OpenAI `/audio/transcriptions` 录音识别端点，故不声明 `DashScopeAsr`。
const DASHSCOPE_REGIONS: &[VendorRegion] = &[
    VendorRegion {
        id: "cn_beijing",
        label: "中国内地（阿里云百炼 · dashscope.aliyuncs.com）",
        endpoints: &[
            VendorEndpoint {
                wire: WireKind::OpenAiChat,
                base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            },
            VendorEndpoint {
                wire: WireKind::DashScopeAsyncImage,
                base_url: "https://dashscope.aliyuncs.com/api/v1",
            },
            VendorEndpoint {
                wire: WireKind::DashScopeTts,
                base_url: "https://dashscope.aliyuncs.com/api/v1",
            },
        ],
        extra_allowed_origins: &[],
    },
    VendorRegion {
        id: "cn_qianwen_maas",
        label: "中国内地（千问开放平台 · maas.qianwenaiapi.com）",
        endpoints: &[
            VendorEndpoint {
                wire: WireKind::OpenAiChat,
                base_url: "https://maas.qianwenaiapi.com/compatible-mode/v1",
            },
            VendorEndpoint {
                wire: WireKind::DashScopeAsyncImage,
                base_url: "https://maas.qianwenaiapi.com/api/v1",
            },
            VendorEndpoint {
                wire: WireKind::DashScopeTts,
                base_url: "https://maas.qianwenaiapi.com/api/v1",
            },
        ],
        extra_allowed_origins: &[],
    },
    VendorRegion {
        id: "intl_singapore",
        label: "国际站（新加坡 · dashscope-intl.aliyuncs.com）",
        endpoints: &[
            VendorEndpoint {
                wire: WireKind::OpenAiChat,
                base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            },
            VendorEndpoint {
                wire: WireKind::DashScopeAsyncImage,
                base_url: "https://dashscope-intl.aliyuncs.com/api/v1",
            },
            VendorEndpoint {
                wire: WireKind::DashScopeTts,
                base_url: "https://dashscope-intl.aliyuncs.com/api/v1",
            },
        ],
        extra_allowed_origins: &["https://ap-southeast-1.maas.qwencloudapi.com"],
    },
    VendorRegion {
        id: "token_plan",
        label: "百炼 / 千问 Token Plan 套餐（仅对话，不支持生图与语音）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
        }],
        extra_allowed_origins: &[
            "https://token-plan.maas.qianwenaiapi.com",
            "https://token-plan.maas.qwencloudapi.com",
            "https://token-plan.ap-southeast-1.maas.aliyuncs.com",
        ],
    },
];

// 来自 `frontend/src/aiProviders.js:103-116`（含 n240 万相 2.7 / Z-Image）与 `crates/moss-voice/src/models/presets.rs:29-37`。
const DASHSCOPE_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "qwen-image-2.0-pro",
        label: "通义千问图像 2.0 Pro（同步生图/改图）",
        capabilities: &["image_gen", "image_edit"],
    },
    StaticModelSpec {
        id: "qwen-image-3.0-pro",
        label: "通义千问图像 3.0 Pro（同步生图/改图）",
        capabilities: &["image_gen", "image_edit"],
    },
    StaticModelSpec {
        id: "qwen-image-3.0",
        label: "通义千问图像 3.0（同步生图/改图）",
        capabilities: &["image_gen", "image_edit"],
    },
    StaticModelSpec {
        id: "qwen-image-2.1-pro",
        label: "通义千问图像 2.1 Pro（同步生图/改图）",
        capabilities: &["image_gen", "image_edit"],
    },
    StaticModelSpec {
        id: "qwen-image-plus",
        label: "通义千问图像 Plus（同步生图/改图）",
        capabilities: &["image_gen", "image_edit"],
    },
    StaticModelSpec {
        id: "qwen-image-edit",
        label: "通义千问图像编辑（同步改图）",
        capabilities: &["image_edit"],
    },
    StaticModelSpec {
        id: "wan2.7-image-pro",
        label: "万相 2.7 Image Pro（异步生图/改图）",
        capabilities: &["image_gen", "image_edit"],
    },
    StaticModelSpec {
        id: "wan2.7-image",
        label: "万相 2.7 Image（异步生图/改图）",
        capabilities: &["image_gen", "image_edit"],
    },
    StaticModelSpec {
        id: "z-image-turbo",
        label: "Z-Image Turbo（同步文生图）",
        capabilities: &["image_gen"],
    },
    StaticModelSpec {
        id: "wan2.6-t2i",
        label: "万相 2.6 文生图（异步）",
        capabilities: &["image_gen"],
    },
    StaticModelSpec {
        id: "wan2.5-t2i-preview",
        label: "万相 2.5 文生图（异步）",
        capabilities: &["image_gen"],
    },
    StaticModelSpec {
        id: "wanx2.1-imageedit",
        label: "万相 2.1 图像编辑（异步改图）",
        capabilities: &["image_edit"],
    },
    StaticModelSpec {
        id: "qwen-audio-3.1-tts-flash",
        label: "Qwen-Audio 3.1 TTS Flash（流式合成/声音克隆）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "qwen-audio-3.1-tts-plus",
        label: "Qwen-Audio 3.1 TTS Plus（高表现力/声音克隆）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "qwen-audio-3.0-tts-flash",
        label: "Qwen-Audio 3.0 TTS Flash（声音克隆）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "qwen-audio-3.0-tts-plus",
        label: "Qwen-Audio 3.0 TTS Plus（声音克隆）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "cosyvoice-v3.5-flash",
        label: "CosyVoice v3.5 Flash（声音克隆）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "cosyvoice-v3.5-plus",
        label: "CosyVoice v3.5 Plus（声音克隆）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "qwen3-tts-flash",
        label: "Qwen3-TTS Flash（系统音色）",
        capabilities: &["tts"],
    },
];

const GEMINI_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（generativelanguage.googleapis.com）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::GeminiGenerate,
        base_url: "https://generativelanguage.googleapis.com",
    }],
    extra_allowed_origins: &[],
}];

const DOUBAO_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "火山引擎 OpenSpeech（openspeech.bytedance.com）",
    endpoints: &[
        VendorEndpoint {
            wire: WireKind::DoubaoAsrWs,
            base_url: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
        },
        VendorEndpoint {
            wire: WireKind::DoubaoTtsWs,
            base_url: "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
        },
    ],
    extra_allowed_origins: &[],
}];

const DOUBAO_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "volc.bigasr.sauc.duration",
        label: "豆包流式识别 1.0 · 小时版",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "volc.bigasr.sauc.concurrent",
        label: "豆包流式识别 1.0 · 并发版",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "volc.seedasr.sauc.duration",
        label: "豆包流式识别 2.0 · 小时版",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "volc.seedasr.sauc.concurrent",
        label: "豆包流式识别 2.0 · 并发版",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "seed-tts-2.0",
        label: "豆包语音合成 2.0",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "seed-tts-1.0",
        label: "豆包语音合成 1.0",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "volc.service_type.10029",
        label: "豆包大模型语音合成 · 并发版",
        capabilities: &["tts"],
    },
];

// `crates/moss-ai-protocol/src/dialect.rs:47`、`capability.rs:670`、`frontend/src/voiceState/sections.js:1253-1288`
// 及 `yetone/magpie`（MIT，`internal/provider/presets.go`）核实的国际站端点。
const SILICONFLOW_REGIONS: &[VendorRegion] = &[
    VendorRegion {
        id: "cn",
        label: "中国内地（api.siliconflow.cn）",
        endpoints: &[
            VendorEndpoint {
                wire: WireKind::OpenAiChat,
                base_url: "https://api.siliconflow.cn/v1",
            },
            VendorEndpoint {
                wire: WireKind::OpenAiImages,
                base_url: "https://api.siliconflow.cn/v1",
            },
            VendorEndpoint {
                wire: WireKind::OpenAiSpeech,
                base_url: "https://api.siliconflow.cn/v1",
            },
            VendorEndpoint {
                wire: WireKind::OpenAiTranscribe,
                base_url: "https://api.siliconflow.cn/v1",
            },
        ],
        extra_allowed_origins: &[],
    },
    VendorRegion {
        id: "intl",
        label: "国际站（api.siliconflow.com）",
        endpoints: &[
            VendorEndpoint {
                wire: WireKind::OpenAiChat,
                base_url: "https://api.siliconflow.com/v1",
            },
            VendorEndpoint {
                wire: WireKind::OpenAiImages,
                base_url: "https://api.siliconflow.com/v1",
            },
            VendorEndpoint {
                wire: WireKind::OpenAiSpeech,
                base_url: "https://api.siliconflow.com/v1",
            },
            VendorEndpoint {
                wire: WireKind::OpenAiTranscribe,
                base_url: "https://api.siliconflow.com/v1",
            },
        ],
        extra_allowed_origins: &[],
    },
];

const SILICONFLOW_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "Qwen/Qwen3-8B",
        label: "Qwen3 8B（对话）",
        capabilities: &["chat", "tool_use", "reasoning"],
    },
    StaticModelSpec {
        id: "Qwen/Qwen2.5-VL-72B-Instruct",
        label: "Qwen2.5-VL 72B（视觉）",
        capabilities: &["chat", "vision"],
    },
    StaticModelSpec {
        id: "FunAudioLLM/SenseVoiceSmall",
        label: "SenseVoiceSmall（语音识别）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "FunAudioLLM/CosyVoice2-0.5B",
        label: "CosyVoice2 0.5B（语音合成）",
        capabilities: &["tts"],
    },
];

// 以下 7 家主流 OpenAI 兼容厂商区域端点均源自 `yetone/magpie`（MIT，`internal/provider/presets.go`）当场核实的官方 HTTPS 地址（无推广参数）。
const DEEPSEEK_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（api.deepseek.com）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::OpenAiChat,
        base_url: "https://api.deepseek.com/v1",
    }],
    extra_allowed_origins: &[],
}];

const MOONSHOT_REGIONS: &[VendorRegion] = &[
    VendorRegion {
        id: "global",
        label: "国际站（api.moonshot.ai）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://api.moonshot.ai/v1",
        }],
        extra_allowed_origins: &[],
    },
    VendorRegion {
        id: "cn",
        label: "中国内地（api.moonshot.cn）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://api.moonshot.cn/v1",
        }],
        extra_allowed_origins: &[],
    },
];

const ZHIPU_REGIONS: &[VendorRegion] = &[
    VendorRegion {
        id: "api",
        label: "按量 API（open.bigmodel.cn/api/paas/v4）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://open.bigmodel.cn/api/paas/v4",
        }],
        extra_allowed_origins: &[],
    },
    VendorRegion {
        id: "coding",
        label: "Coding 套餐（open.bigmodel.cn/api/coding/paas/v4）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://open.bigmodel.cn/api/coding/paas/v4",
        }],
        extra_allowed_origins: &[],
    },
];

const MINIMAX_REGIONS: &[VendorRegion] = &[
    VendorRegion {
        id: "global",
        label: "国际站（api.minimax.io）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://api.minimax.io/v1",
        }],
        extra_allowed_origins: &[],
    },
    VendorRegion {
        id: "cn",
        label: "中国内地（api.minimaxi.com）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://api.minimaxi.com/v1",
        }],
        extra_allowed_origins: &[],
    },
];

const VOLCENGINE_REGIONS: &[VendorRegion] = &[
    VendorRegion {
        id: "api",
        label: "按量 API（ark.cn-beijing.volces.com/api/v3）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://ark.cn-beijing.volces.com/api/v3",
        }],
        extra_allowed_origins: &[],
    },
    VendorRegion {
        id: "coding",
        label: "Coding 套餐（ark.cn-beijing.volces.com/api/coding/v3）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://ark.cn-beijing.volces.com/api/coding/v3",
        }],
        extra_allowed_origins: &[],
    },
    VendorRegion {
        id: "agent",
        label: "Agent Plan 套餐（ark.cn-beijing.volces.com/api/plan/v3）",
        endpoints: &[VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://ark.cn-beijing.volces.com/api/plan/v3",
        }],
        extra_allowed_origins: &[],
    },
];

const XAI_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（api.x.ai）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::OpenAiChat,
        base_url: "https://api.x.ai/v1",
    }],
    extra_allowed_origins: &[],
}];

const GROQ_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（api.groq.com）",
    endpoints: &[
        VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "https://api.groq.com/openai/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiTranscribe,
            base_url: "https://api.groq.com/openai/v1",
        },
    ],
    extra_allowed_origins: &[],
}];

const MAGPIE_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "loopback",
    label: "本机回环（127.0.0.1:3425）",
    endpoints: &[
        VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "http://127.0.0.1:3425/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiImages,
            base_url: "http://127.0.0.1:3425/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiSpeech,
            base_url: "http://127.0.0.1:3425/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiTranscribe,
            base_url: "http://127.0.0.1:3425/v1",
        },
    ],
    extra_allowed_origins: &[],
}];

const OLLAMA_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "loopback",
    label: "本机回环（127.0.0.1:11434）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::OpenAiChat,
        base_url: "http://127.0.0.1:11434/v1",
    }],
    extra_allowed_origins: &[],
}];

const ONE_API_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "loopback",
    label: "本机回环（127.0.0.1:3000）",
    endpoints: &[
        VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "http://127.0.0.1:3000/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiImages,
            base_url: "http://127.0.0.1:3000/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiSpeech,
            base_url: "http://127.0.0.1:3000/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiTranscribe,
            base_url: "http://127.0.0.1:3000/v1",
        },
    ],
    extra_allowed_origins: &[],
}];

// 待第 3 批收敛的默认端口分歧：`registry.rs:90` 为 `http://127.0.0.1:8080/v1`，`frontend/src/aiProviders.js:82` 为 `http://127.0.0.1:1234/v1`。
const CUSTOM_LOOPBACK_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "loopback",
    label: "本机回环（默认 127.0.0.1:8080；兼容 127.0.0.1:1234）",
    endpoints: &[
        VendorEndpoint {
            wire: WireKind::OpenAiChat,
            base_url: "http://127.0.0.1:8080/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiImages,
            base_url: "http://127.0.0.1:8080/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiSpeech,
            base_url: "http://127.0.0.1:8080/v1",
        },
        VendorEndpoint {
            wire: WireKind::OpenAiTranscribe,
            base_url: "http://127.0.0.1:8080/v1",
        },
        VendorEndpoint {
            wire: WireKind::DecideSystemOne,
            base_url: "http://127.0.0.1:8080/v1",
        },
    ],
    extra_allowed_origins: &["http://127.0.0.1:1234"],
}];

const EDGE_TTS_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "微软 Edge 在线朗读（speech.platform.bing.com）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::EdgeTts,
        base_url: "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
    }],
    extra_allowed_origins: &[],
}];

const EDGE_TTS_STATIC_MODELS: &[StaticModelSpec] = &[StaticModelSpec {
    id: "edge-tts",
    label: "微软 Edge 在线朗读（免密钥）",
    capabilities: &["tts"],
}];

const DEEPGRAM_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（api.deepgram.com）",
    endpoints: &[
        VendorEndpoint {
            wire: WireKind::DeepgramAsrWs,
            base_url: DEEPGRAM_LISTEN_URL,
        },
        VendorEndpoint {
            wire: WireKind::DeepgramTts,
            base_url: DEEPGRAM_SPEAK_URL,
        },
    ],
    // 粘贴 https 根地址或整段识别地址也认得出来
    extra_allowed_origins: &["https://api.deepgram.com"],
}];

const DEEPGRAM_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "nova-2",
        label: "Nova-2（中文流式识别）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "nova-3",
        label: "Nova-3（中文流式识别，支持热词）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "aura-2-thalia-en",
        label: "Aura-2 Thalia（英文朗读 · 女声）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "aura-2-andromeda-en",
        label: "Aura-2 Andromeda（英文朗读 · 女声）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "aura-2-helena-en",
        label: "Aura-2 Helena（英文朗读 · 女声）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "aura-2-apollo-en",
        label: "Aura-2 Apollo（英文朗读 · 男声）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "aura-2-arcas-en",
        label: "Aura-2 Arcas（英文朗读 · 男声）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "aura-asteria-en",
        label: "Aura-1 Asteria（英文朗读 · 女声）",
        capabilities: &["tts"],
    },
];

const ELEVENLABS_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（api.elevenlabs.io）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::ElevenLabsTts,
        base_url: ELEVENLABS_API_URL,
    }],
    extra_allowed_origins: &[],
}];

const ELEVENLABS_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "eleven_multilingual_v2",
        label: "Multilingual v2（多语言，含中文）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "eleven_flash_v2_5",
        label: "Flash v2.5（低延迟，含中文）",
        capabilities: &["tts"],
    },
];

const ASSEMBLYAI_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（streaming.assemblyai.com）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::AssemblyAiAsrWs,
        base_url: ASSEMBLYAI_STREAM_URL,
    }],
    // 官方文档里整段识别用这个地址，粘贴它也认得出来，发送时统一走流式端点
    extra_allowed_origins: &["https://api.assemblyai.com"],
}];

const ASSEMBLYAI_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "assemblyai-stt-3-7-realtime-agent",
        label: "STT 3.7 Realtime Agent（中文流式识别，推荐）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "assemblyai-stt-3-7-realtime",
        label: "STT 3.7 Realtime（中文流式识别）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "universal-3-6-pro",
        label: "Universal 3.6 Pro（中文流式识别）",
        capabilities: &["asr"],
    },
];

const FISH_AUDIO_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "default",
    label: "官方（api.fish.audio）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::FishTts,
        base_url: "https://api.fish.audio",
    }],
    extra_allowed_origins: &[],
}];

const FISH_AUDIO_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "s3-pro-free",
        label: "S3 Pro 免费版",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "s3-pro",
        label: "S3 Pro（付费）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "s2.1-pro-free",
        label: "S2.1 Pro 免费版",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "s2.1-pro",
        label: "S2.1 Pro（付费）",
        capabilities: &["tts"],
    },
];

const LOCAL_JEV_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "loopback",
    label: "本机决策网关（127.0.0.1:18090）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::DecideSystemOne,
        base_url: "http://127.0.0.1:18090/v1",
    }],
    extra_allowed_origins: &[],
}];

const LOCAL_ONEJEV_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "onejev_1_6_0_8b",
        label: "OneJev 1.6 0.8B（轻量本地决策）",
        capabilities: &[],
    },
    StaticModelSpec {
        id: "onejev_1_6_4b",
        label: "OneJev 1.6 4B（均衡本地决策）",
        capabilities: &[],
    },
    StaticModelSpec {
        id: "onejev_1_6_9b",
        label: "OneJev 1.6 9B（高精度本地决策）",
        capabilities: &[],
    },
];

const LOCAL_LAYA_STATIC_MODELS: &[StaticModelSpec] = &[StaticModelSpec {
    id: "laya_multilingual",
    label: "Laya 多语言本地决策",
    capabilities: &[],
}];

// 来自 `crates/moss-voice/src/local_models.rs:486-930`：经 `moss-voice-local` / `speech.cpp`（stdin/stdout）或 `audio.cpp`（临时端口）运行，无固定 HTTP 地址。
const LOCAL_SPEECH_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "sense_voice",
        label: "SenseVoice（本地离线识别）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "sense_voice_2025",
        label: "SenseVoice 2025（本地离线识别）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "x_asr_streaming",
        label: "流式 Zipformer（本地离线识别）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "paraformer_streaming",
        label: "流式 Paraformer（本地中英识别）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "qwen3_asr_0_6b",
        label: "Qwen3-ASR 0.6B（本地高精度识别）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "firered_asr2_ctc",
        label: "FireRedASR2-CTC（本地轻量高精度识别）",
        capabilities: &["asr"],
    },
    StaticModelSpec {
        id: "kokoro",
        label: "Kokoro（本地多音色合成）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "kokoro_v11",
        label: "Kokoro v1.1（本地多音色合成）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "matcha_zh_en",
        label: "Matcha 中英双语（本地合成）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "melo_tts_zh_en",
        label: "MeloTTS 中英双语（本地合成）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "qwen3_tts_0_6b",
        label: "Qwen3-TTS 0.6B CustomVoice（speech.cpp 本地合成）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "qwen3_tts_1_7b",
        label: "Qwen3-TTS 1.7B CustomVoice（speech.cpp 本地合成）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "qwen3_tts_1_7b_clone",
        label: "Qwen3-TTS 1.7B Base（audio.cpp 本地克隆）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "zipvoice_distill",
        label: "ZipVoice Distill（本地流匹配合成）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "moss_vits",
        label: "MOSS 原声 VITS（本地单说话人合成）",
        capabilities: &["tts"],
    },
];

// 来自 `crates/moss-voice/src/models/presets.rs:2-5` 与 `frontend/src/voiceState/sections.js:1268-1277`。
const GPT_SOVITS_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "loopback",
    label: "本机自建克隆（127.0.0.1:9880；IndexTTS 127.0.0.1:9881）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::LocalEngine,
        base_url: "http://127.0.0.1:9880",
    }],
    extra_allowed_origins: &["http://127.0.0.1:9881"],
}];

const GPT_SOVITS_STATIC_MODELS: &[StaticModelSpec] = &[
    StaticModelSpec {
        id: "gpt-sovits",
        label: "GPT-SoVITS api_v2.py（自建流式克隆）",
        capabilities: &["tts"],
    },
    StaticModelSpec {
        id: "indextts",
        label: "IndexTTS / IndexTTS2（自建流式克隆）",
        capabilities: &["tts"],
    },
];

/// 全部已登记 AI 厂商与内置本地引擎目录（24 项，顺序稳定）。
pub const VENDORS: &[VendorSpec] = &[
    VendorSpec {
        id: "openrouter",
        name: "OpenRouter",
        legacy_protocol: Some(ProviderProtocolFamily::OpenRouter),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &["sk-or-"],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: OPENROUTER_REGIONS,
        static_models: OPENROUTER_STATIC_MODELS,
    },
    VendorSpec {
        id: "typesafe",
        name: "TypeSafe 官方直连",
        legacy_protocol: Some(ProviderProtocolFamily::TypeSafe),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: true,
        is_local: false,
        gateway_preset: None,
        regions: TYPESAFE_REGIONS,
        static_models: TYPESAFE_STATIC_MODELS,
    },
    VendorSpec {
        id: "openai",
        name: "OpenAI",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        // `sk-proj-` 为 OpenAI 公开项目级密钥前缀（仅作离线前缀建议提示，不代表强制校验）
        key_prefix_hints: &["sk-proj-", "sk-"],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: OPENAI_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "dashscope",
        name: "阿里云百炼 DashScope",
        legacy_protocol: Some(ProviderProtocolFamily::DashScope),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &["sk-sp-", "sk-"],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: DASHSCOPE_REGIONS,
        static_models: DASHSCOPE_STATIC_MODELS,
    },
    VendorSpec {
        id: "gemini",
        name: "Google Gemini 原生接口",
        legacy_protocol: Some(ProviderProtocolFamily::GeminiNative),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::XGoogApiKey),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &["AIza"],
        discovery: ModelDiscoveryMode::GeminiPagedModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: GEMINI_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "doubao",
        name: "豆包流式语音（火山引擎 OpenSpeech）",
        legacy_protocol: Some(ProviderProtocolFamily::DoubaoWs),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::DoubaoApiKeyOrPair),
        key_shape: KeyShape::AppIdAndToken,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: DOUBAO_REGIONS,
        static_models: DOUBAO_STATIC_MODELS,
    },
    VendorSpec {
        id: "siliconflow",
        name: "硅基流动 SiliconFlow",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &["sk-"],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: SILICONFLOW_REGIONS,
        static_models: SILICONFLOW_STATIC_MODELS,
    },
    VendorSpec {
        id: "deepseek",
        name: "DeepSeek",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: DEEPSEEK_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "moonshot",
        name: "Kimi（Moonshot）",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: MOONSHOT_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "zhipu",
        name: "智谱 GLM",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: ZHIPU_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "minimax",
        name: "MiniMax",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: MINIMAX_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "volcengine",
        name: "火山方舟 Ark",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: VOLCENGINE_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "xai",
        name: "xAI",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &["xai-"],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: XAI_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "groq",
        name: "Groq",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &["gsk_"],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: GROQ_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "custom_openai_compat",
        name: "OpenAI 兼容中转（自定义地址）",
        legacy_protocol: Some(ProviderProtocolFamily::OpenAiCompat),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: false,
        gateway_preset: None,
        regions: &[],
        static_models: &[],
    },
    VendorSpec {
        id: "magpie",
        name: "Magpie（本机聚合网关）",
        legacy_protocol: Some(ProviderProtocolFamily::LocalGateway),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::MagpieModelsWithImageKind,
        official_only: false,
        is_local: true,
        gateway_preset: Some(LocalGatewayPreset::Magpie),
        regions: MAGPIE_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "ollama",
        name: "Ollama（本机模型服务）",
        legacy_protocol: Some(ProviderProtocolFamily::LocalGateway),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OllamaTags,
        official_only: false,
        is_local: true,
        gateway_preset: Some(LocalGatewayPreset::Ollama),
        regions: OLLAMA_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "one_api",
        name: "One API / New API（本机聚合网关）",
        legacy_protocol: Some(ProviderProtocolFamily::LocalGateway),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: true,
        gateway_preset: Some(LocalGatewayPreset::OneApi),
        regions: ONE_API_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "custom_loopback",
        name: "自定义本机回环网关",
        legacy_protocol: Some(ProviderProtocolFamily::LocalGateway),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::OpenAiModels,
        official_only: false,
        is_local: true,
        gateway_preset: Some(LocalGatewayPreset::CustomLoopback),
        regions: CUSTOM_LOOPBACK_REGIONS,
        static_models: &[],
    },
    VendorSpec {
        id: "edge_tts",
        name: "微软 Edge 在线朗读（免密钥）",
        legacy_protocol: Some(ProviderProtocolFamily::EdgeTts),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::None),
        key_shape: KeyShape::None,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: true,
        is_local: false,
        gateway_preset: None,
        regions: EDGE_TTS_REGIONS,
        static_models: EDGE_TTS_STATIC_MODELS,
    },
    VendorSpec {
        id: "deepgram",
        name: "Deepgram",
        legacy_protocol: Some(ProviderProtocolFamily::Deepgram),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationToken),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: true,
        is_local: false,
        gateway_preset: None,
        regions: DEEPGRAM_REGIONS,
        static_models: DEEPGRAM_STATIC_MODELS,
    },
    VendorSpec {
        id: "fish_audio",
        name: "Fish Audio 语音合成",
        legacy_protocol: Some(ProviderProtocolFamily::FishAudio),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: true,
        is_local: false,
        gateway_preset: None,
        regions: FISH_AUDIO_REGIONS,
        static_models: FISH_AUDIO_STATIC_MODELS,
    },
    VendorSpec {
        id: "elevenlabs",
        name: "ElevenLabs 语音合成",
        legacy_protocol: Some(ProviderProtocolFamily::ElevenLabs),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::XiApiKey),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: true,
        is_local: false,
        gateway_preset: None,
        regions: ELEVENLABS_REGIONS,
        static_models: ELEVENLABS_STATIC_MODELS,
    },
    VendorSpec {
        id: "assemblyai",
        name: "AssemblyAI 语音识别",
        legacy_protocol: Some(ProviderProtocolFamily::AssemblyAi),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationRaw),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: true,
        is_local: false,
        gateway_preset: None,
        regions: ASSEMBLYAI_REGIONS,
        static_models: ASSEMBLYAI_STATIC_MODELS,
    },
    VendorSpec {
        id: "local_onejev",
        name: "本机 OneJev 1.6（内置决策引擎）",
        legacy_protocol: None,
        keys_url: None,
        auth_scheme: None,
        key_shape: KeyShape::None,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: false,
        is_local: true,
        gateway_preset: None,
        regions: LOCAL_JEV_REGIONS,
        static_models: LOCAL_ONEJEV_STATIC_MODELS,
    },
    VendorSpec {
        id: "local_laya",
        name: "本机 Laya（内置多语言决策引擎）",
        legacy_protocol: None,
        keys_url: None,
        auth_scheme: None,
        key_shape: KeyShape::None,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: false,
        is_local: true,
        gateway_preset: None,
        // 与 `local_onejev` 共用 `LOCAL_JEV_REGIONS`（127.0.0.1:18090）：`match_vendor_by_url` 同地址不区分引擎，默认先命中 `local_onejev`
        regions: LOCAL_JEV_REGIONS,
        static_models: LOCAL_LAYA_STATIC_MODELS,
    },
    VendorSpec {
        id: "local_speech",
        name: "本机语音推理引擎（sherpa-onnx / speech.cpp / audio.cpp）",
        legacy_protocol: None,
        keys_url: None,
        auth_scheme: None,
        key_shape: KeyShape::None,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: false,
        is_local: true,
        gateway_preset: None,
        regions: &[],
        static_models: LOCAL_SPEECH_STATIC_MODELS,
    },
    VendorSpec {
        id: "gpt_sovits",
        name: "GPT-SoVITS / IndexTTS（自建流式声音克隆）",
        legacy_protocol: Some(ProviderProtocolFamily::GptSovits),
        keys_url: None,
        auth_scheme: Some(AuthHeaderScheme::AuthorizationBearer),
        key_shape: KeyShape::ApiKey,
        key_prefix_hints: &[],
        discovery: ModelDiscoveryMode::StaticList,
        official_only: false,
        is_local: true,
        gateway_preset: None,
        regions: GPT_SOVITS_REGIONS,
        static_models: GPT_SOVITS_STATIC_MODELS,
    },
];

// ── 全部 8 个正交用途槽位表 ───────────────────────────────────────────────────

const SLOT_DRAW_IMAGE: SlotSpec = SlotSpec {
    id: "draw_image",
    label: "画板生图 / 改图",
    accepted_wires: &[
        WireKind::OpenAiImages,
        WireKind::OpenAiChat,
        WireKind::GeminiGenerate,
        WireKind::DashScopeAsyncImage,
    ],
    accepted_legacy_protocols: &[
        ProviderProtocolFamily::OpenRouter,
        ProviderProtocolFamily::DashScope,
        ProviderProtocolFamily::OpenAiCompat,
        ProviderProtocolFamily::GeminiNative,
        ProviderProtocolFamily::LocalGateway,
    ],
    // 注：`NoTokenPlanCredential` 在 `draw_image` 上仅针对 `DashScope` 协议生效，统一由 `requires_no_token_plan_for` 判定。
    policies: &[SlotPolicy::NoTokenPlanCredential, SlotPolicy::NoFallback],
};

const SLOT_DRAW_TEXT: SlotSpec = SlotSpec {
    id: "draw_text",
    label: "画板文本与微调",
    accepted_wires: &[WireKind::OpenAiChat, WireKind::GeminiGenerate],
    accepted_legacy_protocols: &[
        ProviderProtocolFamily::OpenRouter,
        ProviderProtocolFamily::DashScope,
        ProviderProtocolFamily::OpenAiCompat,
        ProviderProtocolFamily::GeminiNative,
        ProviderProtocolFamily::LocalGateway,
    ],
    policies: &[SlotPolicy::SupportsSingleLayerFallback],
};

const SLOT_LASER_FEEDBACK: SlotSpec = SlotSpec {
    id: "laser_feedback",
    label: "激光反馈分析",
    accepted_wires: &[
        WireKind::DecideOpenRouter,
        WireKind::DecideSystemOne,
        WireKind::LocalEngine,
    ],
    accepted_legacy_protocols: &[
        ProviderProtocolFamily::OpenRouter,
        ProviderProtocolFamily::TypeSafe,
        ProviderProtocolFamily::LocalGateway,
    ],
    policies: &[SlotPolicy::OfficialOrLoopbackOnly, SlotPolicy::NoFallback],
};

const SLOT_VOICE_LLM: SlotSpec = SlotSpec {
    id: "voice_llm",
    label: "语音对话模型",
    accepted_wires: &[WireKind::OpenAiChat],
    accepted_legacy_protocols: &[
        ProviderProtocolFamily::OpenRouter,
        ProviderProtocolFamily::DashScope,
        ProviderProtocolFamily::OpenAiCompat,
        ProviderProtocolFamily::LocalGateway,
    ],
    policies: &[SlotPolicy::SupportsSingleLayerFallback],
};

const SLOT_VOICE_VISION: SlotSpec = SlotSpec {
    id: "voice_vision",
    label: "语音视觉模型",
    accepted_wires: &[WireKind::OpenAiChat, WireKind::LocalEngine],
    accepted_legacy_protocols: &[
        ProviderProtocolFamily::OpenRouter,
        ProviderProtocolFamily::DashScope,
        ProviderProtocolFamily::OpenAiCompat,
        ProviderProtocolFamily::LocalGateway,
    ],
    policies: &[SlotPolicy::NoFallback],
};

const SLOT_VOICE_TTS: SlotSpec = SlotSpec {
    id: "voice_tts",
    label: "语音合成 TTS",
    accepted_wires: &[
        WireKind::OpenAiSpeech,
        WireKind::DashScopeTts,
        WireKind::DoubaoTtsWs,
        WireKind::EdgeTts,
        WireKind::FishTts,
        WireKind::DeepgramTts,
        WireKind::ElevenLabsTts,
        WireKind::LocalEngine,
    ],
    accepted_legacy_protocols: &[
        ProviderProtocolFamily::DashScope,
        ProviderProtocolFamily::OpenAiCompat,
        ProviderProtocolFamily::LocalGateway,
        ProviderProtocolFamily::DoubaoWs,
        ProviderProtocolFamily::EdgeTts,
        ProviderProtocolFamily::GptSovits,
        ProviderProtocolFamily::FishAudio,
        ProviderProtocolFamily::Deepgram,
        ProviderProtocolFamily::ElevenLabs,
    ],
    policies: &[
        SlotPolicy::NoChatOnlyGateway,
        SlotPolicy::NoTokenPlanCredential,
        SlotPolicy::NoFallback,
    ],
};

const SLOT_VOICE_ASR: SlotSpec = SlotSpec {
    id: "voice_asr",
    label: "语音识别 ASR",
    accepted_wires: &[
        WireKind::OpenAiTranscribe,
        WireKind::DashScopeAsr,
        WireKind::DoubaoAsrWs,
        WireKind::DeepgramAsrWs,
        WireKind::AssemblyAiAsrWs,
        WireKind::LocalEngine,
    ],
    // 按 `n240` (`url.rs` + `storage.rs`)，`voice_asr` 拒绝 `DashScope`（无 `/audio/transcriptions`）。
    accepted_legacy_protocols: &[
        ProviderProtocolFamily::OpenAiCompat,
        ProviderProtocolFamily::LocalGateway,
        ProviderProtocolFamily::DoubaoWs,
        ProviderProtocolFamily::Deepgram,
        ProviderProtocolFamily::AssemblyAi,
    ],
    policies: &[
        SlotPolicy::NoChatOnlyGateway,
        SlotPolicy::NoTokenPlanCredential,
        SlotPolicy::NoFallback,
    ],
};

const SLOT_VOICE_JEV: SlotSpec = SlotSpec {
    id: "voice_jev",
    label: "语音前置筛选",
    accepted_wires: &[
        WireKind::DecideOpenRouter,
        WireKind::DecideSystemOne,
        WireKind::LocalEngine,
    ],
    accepted_legacy_protocols: &[
        ProviderProtocolFamily::OpenRouter,
        ProviderProtocolFamily::TypeSafe,
        ProviderProtocolFamily::LocalGateway,
    ],
    policies: &[SlotPolicy::OfficialOrLoopbackOnly, SlotPolicy::NoFallback],
};

/// 全部 8 个正交业务用途槽位（顺序与 `ModelSlotKind`、`ALL_SLOT_KINDS`、`AI_SLOT_DEFS` 严格一致）。
pub const SLOTS: &[SlotSpec] = &[
    SLOT_DRAW_IMAGE,
    SLOT_DRAW_TEXT,
    SLOT_LASER_FEEDBACK,
    SLOT_VOICE_LLM,
    SLOT_VOICE_VISION,
    SLOT_VOICE_TTS,
    SLOT_VOICE_ASR,
    SLOT_VOICE_JEV,
];

// ── 公开纯离线查询函数（零网络、零 I/O） ─────────────────────────────────────

/// 返回全部已登记厂商与内置本地引擎清单。
pub const fn vendors() -> &'static [VendorSpec] {
    VENDORS
}

/// 返回全部 8 个正交用途槽位清单。
pub const fn slots() -> &'static [SlotSpec] {
    SLOTS
}

/// 返回全部封闭协议线型清单。
pub const fn wires() -> &'static [WireKind] {
    ALL_WIRES
}

/// 按不可变厂商 ID 精确查找厂商定义。
pub fn find_vendor(id: &str) -> Option<&'static VendorSpec> {
    let needle = id.trim();
    if needle.is_empty() {
        return None;
    }
    VENDORS.iter().find(|vendor| vendor.id == needle)
}

/// 按强类型槽位枚举返回唯一真源静态规格（编译期穷举全部 8 个 `ModelSlotKind`，零查找、不可遗漏）。
pub const fn slot_spec(slot: ModelSlotKind) -> &'static SlotSpec {
    match slot {
        ModelSlotKind::DrawImage => &SLOT_DRAW_IMAGE,
        ModelSlotKind::DrawText => &SLOT_DRAW_TEXT,
        ModelSlotKind::LaserFeedback => &SLOT_LASER_FEEDBACK,
        ModelSlotKind::VoiceLlm => &SLOT_VOICE_LLM,
        ModelSlotKind::VoiceVision => &SLOT_VOICE_VISION,
        ModelSlotKind::VoiceTts => &SLOT_VOICE_TTS,
        ModelSlotKind::VoiceAsr => &SLOT_VOICE_ASR,
        ModelSlotKind::VoiceJev => &SLOT_VOICE_JEV,
    }
}

/// 判断指定「用途槽位 × 协议族」是否禁用阿里云 Token Plan 套餐地址（`token-plan.*`）与 `sk-sp-` 套餐密钥。
///
/// 供 `storage.rs` / `registry_bridge.rs` 单点复用，与 [`SlotPolicy::NoTokenPlanCredential`] 严格对齐：
/// - `voice_tts` 与 `voice_asr` 在全部协议下均禁用 Token Plan 凭据；
/// - `draw_image` 在 `DashScope` 协议下禁用 Token Plan 凭据（套餐仅支持大模型对话，不支持生图）。
pub const fn requires_no_token_plan_for(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
) -> bool {
    matches!(slot, ModelSlotKind::VoiceTts | ModelSlotKind::VoiceAsr)
        || matches!(
            (slot, protocol),
            (ModelSlotKind::DrawImage, ProviderProtocolFamily::DashScope)
        )
}

fn validate_official_jev_model_with_prefix<'a>(
    raw: &'a str,
    prefix: &str,
    err_msg: &'static str,
) -> Result<&'a str, &'static str> {
    let trimmed = raw.trim();
    let Some(suffix) = trimmed.strip_prefix(prefix) else {
        return Err(err_msg);
    };
    if suffix.is_empty()
        || trimmed.len() > 64
        || suffix.contains("..")
        || !suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(err_msg);
    }
    Ok(trimmed)
}

/// 校验并规范化 OpenRouter 官方决策模型名（去首尾空白，须以 `typesafe/jev-` 开头、总长 `<= 64`、后缀仅含 `[A-Za-z0-9._-]` 且不含 `..`）。
pub fn validate_official_openrouter_jev_model(raw: &str) -> Result<&str, &'static str> {
    validate_official_jev_model_with_prefix(
        raw,
        "typesafe/jev-",
        "OpenRouter 官方模型须以 typesafe/jev- 开头（如 typesafe/jev-1.14）",
    )
}

/// 校验并规范化 TypeSafe 官方直连决策模型名（去首尾空白，须以 `jev-` 开头、总长 `<= 64`、后缀仅含 `[A-Za-z0-9._-]` 且不含 `..`）。
pub fn validate_official_typesafe_jev_model(raw: &str) -> Result<&str, &'static str> {
    validate_official_jev_model_with_prefix(
        raw,
        "jev-",
        "TypeSafe 官方直连模型须以 jev- 开头（如 jev-latest，不带 typesafe/ 前缀）",
    )
}

fn rejected_slot_protocol_message(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    base_url: &str,
) -> String {
    match protocol {
        ProviderProtocolFamily::TypeSafe => {
            return format!(
                "TypeSafe 直连协议仅支持 Jev 决策槽位（laser_feedback / voice_jev），不能绑定到 {}",
                slot.as_str()
            );
        }
        ProviderProtocolFamily::DoubaoWs => {
            return format!(
                "豆包流式语音协议（doubao_ws）仅支持语音识别与合成槽位（voice_asr / voice_tts），不能绑定到 {}",
                slot.as_str()
            );
        }
        ProviderProtocolFamily::EdgeTts => {
            return format!(
                "微软 Edge 在线朗读协议（edge_tts）仅支持语音合成槽位（voice_tts），不能绑定到 {}",
                slot.as_str()
            );
        }
        ProviderProtocolFamily::GptSovits => {
            return format!(
                "自建声音克隆协议（gpt_sovits）仅支持语音合成槽位（voice_tts），不能绑定到 {}",
                slot.as_str()
            );
        }
        ProviderProtocolFamily::Deepgram => {
            return format!(
                "Deepgram 仅支持语音识别与合成槽位（voice_asr / voice_tts），不能绑定到 {}",
                slot.as_str()
            );
        }
        ProviderProtocolFamily::FishAudio => {
            return format!(
                "Fish Audio 仅支持语音合成槽位（voice_tts），不能绑定到 {}",
                slot.as_str()
            );
        }
        ProviderProtocolFamily::ElevenLabs => {
            return format!(
                "ElevenLabs 仅支持语音合成槽位（voice_tts），不能绑定到 {}",
                slot.as_str()
            );
        }
        ProviderProtocolFamily::AssemblyAi => {
            return format!(
                "AssemblyAI 仅支持语音识别槽位（voice_asr），不能绑定到 {}",
                slot.as_str()
            );
        }
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::DashScope
        | ProviderProtocolFamily::GeminiNative
        | ProviderProtocolFamily::LocalGateway => {}
    }
    match slot {
        ModelSlotKind::LaserFeedback => {
            "加工反馈槽位（laser_feedback）仅允许官方 TypeSafe、OpenRouter 或本机回环网关"
                .to_owned()
        }
        ModelSlotKind::VoiceJev => {
            if protocol == ProviderProtocolFamily::GeminiNative {
                "语音前置筛选槽位（voice_jev）仅允许官方 TypeSafe、OpenRouter 或本机回环网关，暂不支持 Google Gemini 原生协议"
                    .to_owned()
            } else {
                "语音前置筛选槽位（voice_jev）仅允许官方 TypeSafe、OpenRouter 或本机回环网关"
                    .to_owned()
            }
        }
        ModelSlotKind::VoiceLlm
        | ModelSlotKind::VoiceVision
        | ModelSlotKind::VoiceTts
        | ModelSlotKind::VoiceAsr => {
            if protocol == ProviderProtocolFamily::GeminiNative {
                return "当前语音槽位使用 OpenAI 兼容或百炼原生接口，暂不支持 Google Gemini 原生协议"
                    .to_owned();
            }
            if slot == ModelSlotKind::VoiceAsr && protocol == ProviderProtocolFamily::DashScope {
                return validate_whisper_endpoint(protocol, base_url)
                    .err()
                    .unwrap_or("阿里云百炼不提供 OpenAI /audio/transcriptions 录音识别端点")
                    .to_owned();
            }
            if matches!(slot, ModelSlotKind::VoiceTts | ModelSlotKind::VoiceAsr)
                && protocol == ProviderProtocolFamily::OpenRouter
            {
                return format!(
                    "槽位 {} 不支持纯对话网关 OpenRouter，请选用支持语音接口的供应商",
                    slot.as_str()
                );
            }
            format!("槽位 {} 不支持协议 {}", slot.as_str(), protocol.as_str())
        }
        ModelSlotKind::DrawImage | ModelSlotKind::DrawText => {
            format!("槽位 {} 不支持协议 {}", slot.as_str(), protocol.as_str())
        }
    }
}

/// 纯协议与基础端点槽位准入校验（不依赖 `model_id`，适用于尚未选择模型时的就绪态检查与前置门禁）。
///
/// 校验项目（编译期穷举全部 8 个 `ModelSlotKind`）：
/// 1. 基础地址安全校验（`validate_provider_base_url`，`LocalGateway` 额外强制本机回环主机，`EdgeTts` / `Deepgram` / `FishAudio` / `ElevenLabs` / `AssemblyAi` 强制官方源站或回环测试地址）；
/// 2. 协议族白名单（`slot_spec(slot).accepted_legacy_protocols`）；
/// 3. `SlotPolicy::OfficialOrLoopbackOnly` 源站规则（`OpenRouter` 官方源站、`TypeSafe` 官方源站、
///    `LocalGateway` 拒绝操作后缀）；
/// 4. `VoiceAsr` HTTP Whisper 端点白名单（`validate_whisper_endpoint`，`DoubaoWs` / `Deepgram` / `AssemblyAi` 走专用流式协议不适用）；
/// 5. `SlotPolicy::NoChatOnlyGateway` 纯对话网关拦截；
/// 6. `requires_no_token_plan_for(slot, protocol)` 对应的 `token-plan.*` 主机拦截。
pub fn validate_slot_protocol(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    base_url: &str,
) -> Result<(), String> {
    let parsed = validate_provider_base_url(protocol, base_url).map_err(|e| e.to_string())?;
    if protocol == ProviderProtocolFamily::LocalGateway
        && !parsed.host_str().is_some_and(is_loopback_host)
    {
        return Err(
            "本机聚合网关（local_gateway）仅允许本机回环地址（127.0.0.1 / localhost / [::1]）"
                .into(),
        );
    }

    let spec = slot_spec(slot);

    if !spec.accepted_legacy_protocols.contains(&protocol) {
        return Err(rejected_slot_protocol_message(slot, protocol, base_url));
    }

    if protocol == ProviderProtocolFamily::EdgeTts
        && !is_edge_tts_official_wss_url(base_url)
        && !parsed.host_str().is_some_and(is_loopback_host)
    {
        return Err(
            "微软 Edge 在线朗读仅允许官方 wss://speech.platform.bing.com 源站或本机回环测试地址"
                .into(),
        );
    }

    let is_loopback = parsed.host_str().is_some_and(is_loopback_host);
    if protocol == ProviderProtocolFamily::Deepgram
        && !is_loopback
        && !is_deepgram_official_url(base_url)
    {
        return Err(
            "Deepgram 仅允许官方 api.deepgram.com 源站（wss:// 或 https://）或本机回环测试地址"
                .into(),
        );
    }
    if protocol == ProviderProtocolFamily::ElevenLabs
        && !is_loopback
        && !is_elevenlabs_official_https_url(base_url)
    {
        return Err(
            "ElevenLabs 仅允许官方 https://api.elevenlabs.io 源站或本机回环测试地址".into(),
        );
    }
    if protocol == ProviderProtocolFamily::AssemblyAi
        && !is_loopback
        && !is_assemblyai_official_url(base_url)
    {
        return Err("AssemblyAI 仅允许官方 wss://streaming.assemblyai.com、https://api.assemblyai.com 源站或本机回环测试地址".into());
    }
    if protocol == ProviderProtocolFamily::FishAudio
        && !is_loopback
        && !is_fish_audio_official_https_url(base_url)
    {
        return Err("Fish Audio 仅允许官方 https://api.fish.audio 源站或本机回环测试地址".into());
    }

    if spec.policies.contains(&SlotPolicy::OfficialOrLoopbackOnly) {
        let slot_name = match slot {
            ModelSlotKind::LaserFeedback => "加工反馈槽位（laser_feedback）",
            ModelSlotKind::VoiceJev => "语音前置筛选槽位（voice_jev）",
            ModelSlotKind::DrawImage
            | ModelSlotKind::DrawText
            | ModelSlotKind::VoiceLlm
            | ModelSlotKind::VoiceVision
            | ModelSlotKind::VoiceTts
            | ModelSlotKind::VoiceAsr => spec.label,
        };
        match protocol {
            ProviderProtocolFamily::OpenRouter => {
                if !is_openrouter_https_url(base_url) {
                    return Err(format!(
                        "{slot_name}云端模式仅允许官方 https://openrouter.ai 源站"
                    ));
                }
            }
            ProviderProtocolFamily::TypeSafe => {
                if !is_typesafe_https_url(base_url) {
                    return Err("TypeSafe 官方直连仅允许官方 https://api.typesafe.ai 源站".into());
                }
            }
            ProviderProtocolFamily::LocalGateway => {
                if has_local_gateway_decision_operation_suffix(&parsed) {
                    return Err(
                        "本机网关决策槽位请填基础地址（如 http://127.0.0.1:3425/v1），不要包含操作后缀"
                            .into(),
                    );
                }
            }
            ProviderProtocolFamily::OpenAiCompat
            | ProviderProtocolFamily::DashScope
            | ProviderProtocolFamily::GeminiNative
            | ProviderProtocolFamily::DoubaoWs
            | ProviderProtocolFamily::EdgeTts
            | ProviderProtocolFamily::GptSovits
            | ProviderProtocolFamily::Deepgram
            | ProviderProtocolFamily::FishAudio
            | ProviderProtocolFamily::ElevenLabs
            | ProviderProtocolFamily::AssemblyAi => {
                return Err(format!(
                    "{slot_name}仅允许官方 TypeSafe、OpenRouter 或本机回环网关"
                ));
            }
        }
    }

    if slot == ModelSlotKind::VoiceAsr
        && !matches!(
            protocol,
            ProviderProtocolFamily::DoubaoWs
                | ProviderProtocolFamily::Deepgram
                | ProviderProtocolFamily::AssemblyAi
        )
    {
        validate_whisper_endpoint(protocol, base_url).map_err(str::to_owned)?;
    }

    if spec.policies.contains(&SlotPolicy::NoChatOnlyGateway)
        && let Some(gateway) = chat_only_gateway_name(base_url)
    {
        return Err(format!(
            "槽位 {} 不支持纯对话网关 {gateway}，请选用支持语音接口的供应商",
            slot.as_str()
        ));
    }

    if requires_no_token_plan_for(slot, protocol) && is_token_plan_host(base_url) {
        return Err(format!(
            "槽位 {} 不支持阿里云 Token Plan 套餐地址（仅大模型对话可用），请换用按量付费地址与 sk- 密钥",
            slot.as_str()
        ));
    }

    Ok(())
}

/// 唯一权威槽位准入门禁（编译期穷举全部 8 个 `ModelSlotKind`，纯离线、零网络、零数据库依赖）。
///
/// 统一收口写入侧（`storage.rs`）与运行侧（`registry_bridge.rs` / `jev_feedback.rs`）的槽位策略：
/// 1. 复用 [`validate_slot_protocol`] 完成基础地址、协议族白名单、源站策略、纯对话网关与 Token Plan 主机门禁；
/// 2. 通用 `model_id` 安全校验（`validate_model_id`）；
/// 3. `GeminiNative` 单段模型名校验（`validate_gemini_model_id`）；
/// 4. `SlotPolicy::OfficialOrLoopbackOnly` 对应的官方决策模型前缀校验（`OpenRouter` `typesafe/jev-*`、`TypeSafe` `jev-*`）；
/// 5. 语音 `VoiceAsr`/`VoiceTts` 音频模型门禁（`validate_http_audio_model`）；`FishAudio` 另查官方模型枚举，防未知模型名按付费模型扣费，`Deepgram` 另查识别 / 朗读模型没有选反。
pub fn validate_slot_admission(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    base_url: &str,
    model_id: &str,
) -> Result<(), String> {
    validate_slot_protocol(slot, protocol, base_url)?;

    let valid_model = validate_model_id(model_id).map_err(str::to_owned)?;
    let spec = slot_spec(slot);

    if protocol == ProviderProtocolFamily::GeminiNative {
        validate_gemini_model_id(valid_model).map_err(str::to_owned)?;
    }

    if spec.policies.contains(&SlotPolicy::OfficialOrLoopbackOnly) {
        match protocol {
            ProviderProtocolFamily::OpenRouter => {
                validate_official_openrouter_jev_model(valid_model).map_err(str::to_owned)?;
            }
            ProviderProtocolFamily::TypeSafe => {
                validate_official_typesafe_jev_model(valid_model).map_err(str::to_owned)?;
            }
            ProviderProtocolFamily::LocalGateway
            | ProviderProtocolFamily::OpenAiCompat
            | ProviderProtocolFamily::DashScope
            | ProviderProtocolFamily::GeminiNative
            | ProviderProtocolFamily::DoubaoWs
            | ProviderProtocolFamily::EdgeTts
            | ProviderProtocolFamily::GptSovits
            | ProviderProtocolFamily::Deepgram
            | ProviderProtocolFamily::FishAudio
            | ProviderProtocolFamily::ElevenLabs
            | ProviderProtocolFamily::AssemblyAi => {}
        }
    }

    // AssemblyAI 走自己的流式协议，官方流式模型名本身就带 `-realtime`。
    if matches!(slot, ModelSlotKind::VoiceAsr | ModelSlotKind::VoiceTts)
        && protocol != ProviderProtocolFamily::AssemblyAi
    {
        validate_http_audio_model(valid_model).map_err(str::to_owned)?;
    }

    if protocol == ProviderProtocolFamily::FishAudio {
        validate_fish_audio_model(valid_model)?;
    }

    // Deepgram 一张卡管两个用途，模型名决定用途：`aura-*` 只会朗读，其余只会识别。
    if protocol == ProviderProtocolFamily::Deepgram {
        let is_aura = valid_model.starts_with("aura-");
        if slot == ModelSlotKind::VoiceTts && !is_aura {
            return Err(format!(
                "Deepgram 朗读须选 aura- 开头的模型，{valid_model} 是识别模型"
            ));
        }
        if slot == ModelSlotKind::VoiceAsr && is_aura {
            return Err(format!(
                "{valid_model} 是 Deepgram 朗读模型，语音识别请选 nova-2 或 nova-3"
            ));
        }
    }

    Ok(())
}

fn compat_chat_completions_url(
    protocol: ProviderProtocolFamily,
    cleaned_base_url: &str,
) -> Result<String, String> {
    match protocol {
        ProviderProtocolFamily::DashScope => {
            let api_base = dashscope_api_base_url(cleaned_base_url);
            let prefix = api_base
                .strip_suffix("/api/v1")
                .unwrap_or(cleaned_base_url)
                .trim_end_matches('/');
            Ok(format!("{prefix}/compatible-mode/v1/chat/completions"))
        }
        ProviderProtocolFamily::OpenRouter
        | ProviderProtocolFamily::OpenAiCompat
        | ProviderProtocolFamily::LocalGateway => {
            let base = llm_base_url(cleaned_base_url);
            if base.is_empty() {
                return Err("接口地址为空".into());
            }
            Ok(format!("{base}/chat/completions"))
        }
        ProviderProtocolFamily::TypeSafe
        | ProviderProtocolFamily::GeminiNative
        | ProviderProtocolFamily::DoubaoWs
        | ProviderProtocolFamily::EdgeTts
        | ProviderProtocolFamily::GptSovits
        | ProviderProtocolFamily::Deepgram
        | ProviderProtocolFamily::FishAudio
        | ProviderProtocolFamily::ElevenLabs
        | ProviderProtocolFamily::AssemblyAi => Err(format!(
            "协议 {} 不支持 OpenAI 兼容 /chat/completions 端点",
            protocol.as_str()
        )),
    }
}

/// ElevenLabs 音色列表地址。
pub fn elevenlabs_voices_url(base_url: &str) -> Result<String, String> {
    elevenlabs_endpoint_url(base_url, "/voices")
}

fn elevenlabs_endpoint_url(base_url: &str, operation: &str) -> Result<String, String> {
    validate_slot_protocol(
        ModelSlotKind::VoiceTts,
        ProviderProtocolFamily::ElevenLabs,
        base_url,
    )?;
    let cleaned = clean_scheme_and_whitespace(base_url);
    let root = if is_elevenlabs_official_https_url(&cleaned) {
        ELEVENLABS_API_URL
    } else {
        &cleaned
    };
    Ok(versioned_endpoint_url(root, operation))
}

/// 本机回环测试地址补齐 `/v1<operation>`（已带 `/v1` 或完整端点时不重复追加）。
fn versioned_endpoint_url(cleaned_base_url: &str, operation: &str) -> String {
    let base = cleaned_base_url
        .strip_suffix(operation)
        .unwrap_or(cleaned_base_url);
    let base = base.strip_suffix("/v1").unwrap_or(base);
    format!("{}/v1{operation}", base.trim_end_matches('/'))
}

/// Deepgram 识别与朗读共用一条账本地址：先去掉另一条线的操作后缀，再补本条线的。
fn deepgram_loopback_url(cleaned_base_url: &str, operation: &str) -> String {
    let base = ["/v1/listen", "/v1/speak"]
        .into_iter()
        .find_map(|suffix| cleaned_base_url.strip_suffix(suffix))
        .unwrap_or(cleaned_base_url);
    versioned_endpoint_url(base, operation)
}

const DOUBAO_ASR_WS_SUFFIXES: &[&str] = &[
    "/api/v3/sauc/bigmodel_async",
    "/api/v3/sauc/bigmodel_nostream",
    "/api/v3/sauc/bigmodel",
];
const DOUBAO_TTS_WS_SUFFIXES: &[&str] = &["/api/v3/tts/bidirection", "/api/v3/tts/unidirectional"];

fn doubao_ws_effective_url(cleaned_base_url: &str, slot: ModelSlotKind) -> Result<String, String> {
    let parsed = Url::parse(cleaned_base_url).map_err(|_| "豆包流式地址格式无效".to_owned())?;
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "豆包流式地址缺少主机名".to_owned())?;
    let origin = match parsed.port() {
        Some(port) => format!("{}://{host}:{port}", parsed.scheme()),
        None => format!("{}://{host}", parsed.scheme()),
    };
    let raw_path = parsed.path().trim_end_matches('/');

    match slot {
        ModelSlotKind::VoiceAsr => {
            if let Some((prefix, matched)) = DOUBAO_ASR_WS_SUFFIXES.iter().find_map(|&s| {
                raw_path
                    .strip_suffix(s)
                    .map(|p| (p.trim_end_matches('/'), s))
            }) {
                return Ok(format!("{origin}{prefix}{matched}"));
            }
            if let Some(prefix) = DOUBAO_TTS_WS_SUFFIXES
                .iter()
                .chain(std::iter::once(&"/api/v3"))
                .find_map(|&s| raw_path.strip_suffix(s))
            {
                let prefix = prefix.trim_end_matches('/');
                return Ok(format!("{origin}{prefix}/api/v3/sauc/bigmodel_async"));
            }
            if raw_path.is_empty() {
                return Ok(format!("{origin}/api/v3/sauc/bigmodel_async"));
            }
            Ok(cleaned_base_url.to_owned())
        }
        ModelSlotKind::VoiceTts => {
            if let Some((prefix, matched)) = DOUBAO_TTS_WS_SUFFIXES.iter().find_map(|&s| {
                raw_path
                    .strip_suffix(s)
                    .map(|p| (p.trim_end_matches('/'), s))
            }) {
                return Ok(format!("{origin}{prefix}{matched}"));
            }
            if let Some(prefix) = DOUBAO_ASR_WS_SUFFIXES
                .iter()
                .chain(std::iter::once(&"/api/v3"))
                .find_map(|&s| raw_path.strip_suffix(s))
            {
                let prefix = prefix.trim_end_matches('/');
                return Ok(format!("{origin}{prefix}/api/v3/tts/bidirection"));
            }
            if raw_path.is_empty() {
                return Ok(format!("{origin}/api/v3/tts/bidirection"));
            }
            Ok(cleaned_base_url.to_owned())
        }
        _ => Err(format!(
            "槽位 {} 不支持协议 {}",
            slot.as_str(),
            ProviderProtocolFamily::DoubaoWs.as_str()
        )),
    }
}

const LOCAL_GATEWAY_DECISION_FORBIDDEN_SUFFIXES: &[&str] = &[
    "/chat/completions",
    "/images/generations",
    "/images/edits",
    "/audio/transcriptions",
    "/audio/speech",
    "/api/show",
    "/api/tags",
    "/models",
    "/systemone",
    "/decisions",
];

fn has_local_gateway_decision_operation_suffix(parsed: &Url) -> bool {
    let lower_path = parsed.path().trim_end_matches('/').to_ascii_lowercase();
    LOCAL_GATEWAY_DECISION_FORBIDDEN_SUFFIXES
        .iter()
        .any(|suffix| lower_path.ends_with(suffix))
}

fn local_gateway_decision_url(cleaned_base_url: &str) -> String {
    format!("{}/systemone", cleaned_base_url.trim_end_matches('/'))
}

fn idempotent_gemini_generate_content_url(
    cleaned_base_url: &str,
    model_id: &str,
) -> Result<String, String> {
    let base = if let Some((prefix, tail)) = cleaned_base_url.rsplit_once("/v1beta/models/")
        && let Some((model_seg, action)) = tail.split_once(':')
        && matches!(action, "generateContent" | "streamGenerateContent")
        && validate_gemini_model_id(model_seg).is_ok()
    {
        prefix
    } else {
        cleaned_base_url
    };
    gemini_generate_content_url(base, model_id)
}

/// 单一权威槽位有效请求 URL 推导器（编译期穷举全部 8 个 `ModelSlotKind`）。
///
/// 始终先执行 [`validate_slot_admission`] 防止任何协议、源站、模型或纯对话网关绕过：
/// - `VoiceLlm` / `VoiceVision`：OpenAI 兼容 `.../chat/completions`（`DashScope` 归一为 `.../compatible-mode/v1/chat/completions`）；
/// - `VoiceJev` / `LaserFeedback`：`TypeSafe` 固定 `https://api.typesafe.ai/v1/systemone`，
///   `OpenRouter` 官方固定 `https://openrouter.ai/api/alpha/decisions`，
///   `LocalGateway` 须填基础地址（拒绝操作后缀以防与绑定范围指纹失配）后拼 `/systemone`；
/// - `VoiceAsr`：`OpenAiCompat` / `LocalGateway` 复用 [`asr_full_url`]，
///   `DoubaoWs` 对默认/裸域/`/api/v3`/TTS 路径归一到 `<origin><prefix>/api/v3/sauc/bigmodel_async`（已有 SAUC 路径或自定义路径原样保留）；
/// - `VoiceTts`：`DashScope` 复用 [`dashscope_tts_url_for_model`]，`OpenAiCompat` / `LocalGateway` 复用 [`tts_full_url`]，
///   `DoubaoWs` 对默认/裸域/`/api/v3`/ASR 路径归一到 `<origin><prefix>/api/v3/tts/bidirection`（已有 TTS 路径或自定义路径原样保留），
///   `EdgeTts` 官方源站归一到 `wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1`（本机回环原样保留），
///   `GptSovits` 复用 [`gpt_sovits_tts_url`] 剥单遍尾 `/tts` 并补齐 `/tts`；
/// - `DrawText`：`DashScope` 走 `.../compatible-mode/v1/chat/completions`，`GeminiNative` 走 `:generateContent`，其余走 `.../chat/completions`；
/// - `DrawImage`：`DashScope` 归一为 `.../api/v1` 基础端点、`GeminiNative` 走 `:generateContent`，其余返回清洗后基础端点，
///   最终异步生图 / 改图 / 多模态方言子路径交由 `draw_ai_cloud` 按 `(ImageApiDialect, is_edit, model)` 继续分派。
pub fn resolve_slot_effective_url(
    slot: ModelSlotKind,
    protocol: ProviderProtocolFamily,
    base_url: &str,
    model_id: &str,
) -> Result<String, String> {
    validate_slot_admission(slot, protocol, base_url, model_id)?;
    let valid_model = model_id.trim();
    let cleaned = clean_scheme_and_whitespace(base_url);
    if cleaned.is_empty() {
        return Err("接口地址为空".into());
    }

    match slot {
        ModelSlotKind::VoiceLlm | ModelSlotKind::VoiceVision => {
            compat_chat_completions_url(protocol, &cleaned)
        }
        ModelSlotKind::VoiceJev | ModelSlotKind::LaserFeedback => match protocol {
            ProviderProtocolFamily::TypeSafe => Ok(TYPESAFE_SYSTEMONE_URL.to_owned()),
            ProviderProtocolFamily::OpenRouter => Ok(OPENROUTER_DECISIONS_URL.to_owned()),
            ProviderProtocolFamily::LocalGateway => Ok(local_gateway_decision_url(&cleaned)),
            ProviderProtocolFamily::OpenAiCompat
            | ProviderProtocolFamily::DashScope
            | ProviderProtocolFamily::GeminiNative
            | ProviderProtocolFamily::DoubaoWs
            | ProviderProtocolFamily::EdgeTts
            | ProviderProtocolFamily::GptSovits
            | ProviderProtocolFamily::Deepgram
            | ProviderProtocolFamily::FishAudio
            | ProviderProtocolFamily::ElevenLabs
            | ProviderProtocolFamily::AssemblyAi => Err(format!(
                "槽位 {} 不支持协议 {}",
                slot.as_str(),
                protocol.as_str()
            )),
        },
        ModelSlotKind::VoiceAsr => match protocol {
            ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
                let full = asr_full_url(&cleaned);
                if full.is_empty() {
                    return Err("语音识别地址为空".into());
                }
                Ok(full)
            }
            ProviderProtocolFamily::DoubaoWs => doubao_ws_effective_url(&cleaned, slot),
            ProviderProtocolFamily::Deepgram => Ok(if is_deepgram_official_url(&cleaned) {
                DEEPGRAM_LISTEN_URL.to_owned()
            } else {
                deepgram_loopback_url(&with_ws_scheme(&cleaned), "/listen")
            }),
            ProviderProtocolFamily::AssemblyAi => Ok(if is_assemblyai_official_url(&cleaned) {
                ASSEMBLYAI_STREAM_URL.to_owned()
            } else {
                let base = with_ws_scheme(&cleaned);
                let base = ["/v3/ws", "/v3"]
                    .into_iter()
                    .find_map(|suffix| base.strip_suffix(suffix))
                    .unwrap_or(&base);
                format!("{}/v3/ws", base.trim_end_matches('/'))
            }),
            ProviderProtocolFamily::OpenRouter
            | ProviderProtocolFamily::TypeSafe
            | ProviderProtocolFamily::DashScope
            | ProviderProtocolFamily::GeminiNative
            | ProviderProtocolFamily::EdgeTts
            | ProviderProtocolFamily::GptSovits
            | ProviderProtocolFamily::FishAudio
            | ProviderProtocolFamily::ElevenLabs => Err(format!(
                "槽位 {} 不支持协议 {}",
                slot.as_str(),
                protocol.as_str()
            )),
        },
        ModelSlotKind::VoiceTts => match protocol {
            ProviderProtocolFamily::DashScope => {
                let full = dashscope_tts_url_for_model(&cleaned, valid_model);
                if full.is_empty() {
                    return Err("千问语音合成地址为空".into());
                }
                Ok(full)
            }
            ProviderProtocolFamily::OpenAiCompat | ProviderProtocolFamily::LocalGateway => {
                let full = tts_full_url(&cleaned);
                if full.is_empty() {
                    return Err("语音合成地址为空".into());
                }
                Ok(full)
            }
            ProviderProtocolFamily::DoubaoWs => doubao_ws_effective_url(&cleaned, slot),
            ProviderProtocolFamily::EdgeTts => {
                if is_edge_tts_official_wss_url(&cleaned) {
                    Ok(EDGE_TTS_OFFICIAL_URL.to_owned())
                } else {
                    Ok(cleaned)
                }
            }
            ProviderProtocolFamily::GptSovits => {
                let full = gpt_sovits_tts_url(&cleaned);
                if full.is_empty() {
                    return Err("自建声音克隆地址为空".into());
                }
                Ok(full)
            }
            ProviderProtocolFamily::FishAudio => {
                Ok(if is_fish_audio_official_https_url(&cleaned) {
                    FISH_AUDIO_TTS_URL.to_owned()
                } else {
                    versioned_endpoint_url(&cleaned, "/tts")
                })
            }
            ProviderProtocolFamily::Deepgram => Ok(if is_deepgram_official_url(&cleaned) {
                DEEPGRAM_SPEAK_URL.to_owned()
            } else {
                deepgram_loopback_url(&with_http_scheme(&cleaned), "/speak")
            }),
            ProviderProtocolFamily::ElevenLabs => {
                elevenlabs_endpoint_url(&cleaned, "/text-to-speech")
            }
            ProviderProtocolFamily::OpenRouter
            | ProviderProtocolFamily::TypeSafe
            | ProviderProtocolFamily::GeminiNative
            | ProviderProtocolFamily::AssemblyAi => Err(format!(
                "槽位 {} 不支持协议 {}",
                slot.as_str(),
                protocol.as_str()
            )),
        },
        ModelSlotKind::DrawText => match protocol {
            ProviderProtocolFamily::GeminiNative => {
                idempotent_gemini_generate_content_url(&cleaned, valid_model)
            }
            ProviderProtocolFamily::OpenRouter
            | ProviderProtocolFamily::DashScope
            | ProviderProtocolFamily::OpenAiCompat
            | ProviderProtocolFamily::LocalGateway => {
                compat_chat_completions_url(protocol, &cleaned)
            }
            ProviderProtocolFamily::TypeSafe
            | ProviderProtocolFamily::DoubaoWs
            | ProviderProtocolFamily::EdgeTts
            | ProviderProtocolFamily::GptSovits
            | ProviderProtocolFamily::Deepgram
            | ProviderProtocolFamily::FishAudio
            | ProviderProtocolFamily::ElevenLabs
            | ProviderProtocolFamily::AssemblyAi => Err(format!(
                "槽位 {} 不支持协议 {}",
                slot.as_str(),
                protocol.as_str()
            )),
        },
        ModelSlotKind::DrawImage => match protocol {
            ProviderProtocolFamily::DashScope => Ok(dashscope_api_base_url(&cleaned)),
            ProviderProtocolFamily::GeminiNative => {
                idempotent_gemini_generate_content_url(&cleaned, valid_model)
            }
            ProviderProtocolFamily::OpenRouter
            | ProviderProtocolFamily::OpenAiCompat
            | ProviderProtocolFamily::LocalGateway => Ok(cleaned),
            ProviderProtocolFamily::TypeSafe
            | ProviderProtocolFamily::DoubaoWs
            | ProviderProtocolFamily::EdgeTts
            | ProviderProtocolFamily::GptSovits
            | ProviderProtocolFamily::Deepgram
            | ProviderProtocolFamily::FishAudio
            | ProviderProtocolFamily::ElevenLabs
            | ProviderProtocolFamily::AssemblyAi => Err(format!(
                "槽位 {} 不支持协议 {}",
                slot.as_str(),
                protocol.as_str()
            )),
        },
    }
}

/// 按不可变槽位 ID 精确查找槽位定义。
pub fn find_slot(id: &str) -> Option<&'static SlotSpec> {
    let needle = id.trim();
    if needle.is_empty() {
        return None;
    }
    SLOTS.iter().find(|slot| slot.id == needle)
}

/// 纯离线按 API Key 前缀返回可能匹配的厂商建议（绝不联网、绝不打印或保存 `raw_key`）。
///
/// 采用最长匹配前缀优先：例如 `sk-or-*` 仅建议 `openrouter`，`sk-sp-*` 仅建议 `dashscope`，
/// `sk-proj-*` 仅建议 `openai`，而通用 `sk-*` 返回共享该前缀的候选厂商列表。
pub fn suggest_vendors_by_key_prefix(raw_key: &str) -> Vec<&'static VendorSpec> {
    let trimmed = raw_key.trim();
    if trimmed.len() < MIN_KEY_PREFIX_INPUT_LEN
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Vec::new();
    }

    let mut best_len = 0usize;
    let mut matches: Vec<&'static VendorSpec> = Vec::new();

    for vendor in VENDORS {
        let vendor_best = vendor
            .key_prefix_hints
            .iter()
            .copied()
            .filter(|hint| !hint.is_empty() && trimmed.starts_with(hint))
            .map(str::len)
            .max();
        let Some(len) = vendor_best else {
            continue;
        };
        if len > best_len {
            best_len = len;
            matches.clear();
            matches.push(vendor);
        } else if len == best_len {
            matches.push(vendor);
        }
    }

    matches
}

fn origin_matches(input: &Url, target: &Url, is_local: bool) -> bool {
    if input.scheme() != target.scheme() {
        return false;
    }
    let (Some(in_host), Some(target_host)) = (input.host_str(), target.host_str()) else {
        return false;
    };
    if input.port_or_known_default() != target.port_or_known_default() {
        return false;
    }
    if in_host.eq_ignore_ascii_case(target_host) {
        return true;
    }
    is_local && is_loopback_host(in_host) && is_loopback_host(target_host)
}

fn path_matches_endpoint(in_path: &str, ep_path: &str) -> Option<(u8, usize)> {
    if ep_path.is_empty() {
        return Some((2, 0));
    }
    if in_path == ep_path {
        return Some((3, ep_path.len()));
    }
    if let Some(rest) = in_path.strip_prefix(ep_path)
        && rest.starts_with('/')
    {
        return Some((3, ep_path.len()));
    }
    // 兼容用户填裸根域名（如 `https://dashscope.aliyuncs.com`、`https://api.typesafe.ai`、`https://openrouter.ai`）。
    if in_path.is_empty() {
        return Some((1, 0));
    }
    None
}

fn parse_catalog_url(raw_url: &str) -> Option<Url> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c == '<' || c == '>' || c.is_control())
    {
        return None;
    }

    let scheme_end = trimmed.find("://")?;
    let scheme_prefix = &trimmed[..scheme_end];
    if !(scheme_prefix.eq_ignore_ascii_case("https")
        || scheme_prefix.eq_ignore_ascii_case("http")
        || scheme_prefix.eq_ignore_ascii_case("wss")
        || scheme_prefix.eq_ignore_ascii_case("ws"))
    {
        return None;
    }
    let after_scheme = &trimmed[scheme_end + 3..];
    let before_query = after_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(after_scheme);
    if before_query.contains('\\') {
        return None;
    }
    if let Some(slash_idx) = before_query.find('/')
        && raw_path_has_traversal(&before_query[slash_idx..], true)
    {
        return None;
    }

    let parsed = Url::parse(trimmed).ok()?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
        || has_forbidden_secret_query(&parsed)
    {
        return None;
    }
    Some(parsed)
}

fn region_matches_url(parsed: &Url, region: &VendorRegion, is_local: bool) -> bool {
    let in_path = parsed.path().trim_end_matches('/');
    let endpoint_matched = region.endpoints.iter().any(|ep| {
        let Ok(ep_parsed) = Url::parse(ep.base_url) else {
            return false;
        };
        if !origin_matches(parsed, &ep_parsed, is_local) {
            return false;
        }
        let ep_path = ep_parsed.path().trim_end_matches('/');
        path_matches_endpoint(in_path, ep_path).is_some()
    });
    if endpoint_matched {
        return true;
    }
    region.extra_allowed_origins.iter().any(|extra| {
        Url::parse(extra)
            .ok()
            .is_some_and(|target| origin_matches(parsed, &target, is_local))
    })
}

/// 纯离线按源站（协议 + 主机 + 有效端口）与路径前缀匹配目录中的 `(厂商, 区域)`。
///
/// 安全拦截：拒绝空白、占位符 `<`/`>`、账号密码 `userinfo`、`#` 片段、反斜杠或 `.`/`..` 路径穿越、
/// 携带敏感查询参数（如 `?key=...`）以及协议/端口失配的输入。
pub fn match_vendor_by_url(raw_url: &str) -> Option<(&'static VendorSpec, &'static VendorRegion)> {
    let parsed = parse_catalog_url(raw_url)?;

    let in_path = parsed.path().trim_end_matches('/');
    let mut best: Option<((u8, usize), &'static VendorSpec, &'static VendorRegion)> = None;

    for vendor in VENDORS {
        for region in vendor.regions {
            for ep in region.endpoints {
                let Ok(ep_parsed) = Url::parse(ep.base_url) else {
                    continue;
                };
                if !origin_matches(&parsed, &ep_parsed, vendor.is_local) {
                    continue;
                }
                let ep_path = ep_parsed.path().trim_end_matches('/');
                if let Some(rank) = path_matches_endpoint(in_path, ep_path)
                    && best.is_none_or(|(best_rank, _, _)| rank > best_rank)
                {
                    best = Some((rank, vendor, region));
                }
            }
            for extra in region.extra_allowed_origins {
                let Ok(extra_parsed) = Url::parse(extra) else {
                    continue;
                };
                if !origin_matches(&parsed, &extra_parsed, vendor.is_local) {
                    continue;
                }
                let rank = (0u8, 0usize);
                if best.is_none_or(|(best_rank, _, _)| rank > best_rank) {
                    best = Some((rank, vendor, region));
                }
            }
        }
    }

    best.map(|(_, vendor, region)| (vendor, region))
}

/// 纯离线推导账本记录的 `(vendor_id, region_id)`（零网络、零 I/O）。
///
/// 仅当 [`match_vendor_by_url`] 命中的 `vendor.legacy_protocol == Some(protocol)` 时才采用 URL 识别结果，
/// 否则按 `(protocol, gateway_preset)` 回退到对应协议族的默认厂商且 `region_id = None`（因源站未命中已知区域），
/// 保证任何 `(protocol, gateway_preset, base_url)` 组合的推导结果 100% 通过 [`validate_vendor_region_for_provider`]：
/// - `OpenRouter` → `(Some("openrouter"), None)`（命中官方 `openrouter.ai` 时为 `(Some("openrouter"), Some("default"))`）
/// - `TypeSafe` → `(Some("typesafe"), None)`（命中官方 `api.typesafe.ai` 时为 `(Some("typesafe"), Some("default"))`）
/// - `GeminiNative` → `(Some("gemini"), None)`（命中官方 `generativelanguage.googleapis.com` 时为 `(Some("gemini"), Some("default"))`）
/// - `DashScope` → `(Some("dashscope"), None)`（命中百炼 / 千问已知区域时返回对应 `region_id`）
/// - `OpenAiCompat` → `(Some("custom_openai_compat"), None)`（命中 OpenAI / 硅基流动 / DeepSeek / Kimi / 智谱 / MiniMax / 火山方舟 / xAI / Groq 时返回对应 `(vendor_id, region_id)`）
/// - `DoubaoWs` → `(Some("doubao"), None)`（命中官方 `openspeech.bytedance.com` ASR/TTS 端点时为 `(Some("doubao"), Some("default"))`）
/// - `EdgeTts` → `(Some("edge_tts"), None)`（命中官方 `speech.platform.bing.com` 端点时为 `(Some("edge_tts"), Some("default"))`）
/// - `GptSovits` → `(Some("gpt_sovits"), None)`（命中回环 `:9880` / `:9881` 时为 `(Some("gpt_sovits"), Some("loopback"))`）
/// - `LocalGateway` + `Magpie` → `(Some("magpie"), None)`（命中回环 `:3425` 时为 `(Some("magpie"), Some("loopback"))`）
/// - `LocalGateway` + `Ollama` → `(Some("ollama"), None)`（命中回环 `:11434` 时为 `(Some("ollama"), Some("loopback"))`）
/// - `LocalGateway` + `OneApi` → `(Some("one_api"), None)`（命中回环 `:3000` 时为 `(Some("one_api"), Some("loopback"))`）
/// - `LocalGateway` + `CustomLoopback` / `None` → `(Some("custom_loopback"), None)`（命中回环 `:8080` 或 `:1234` 时为 `(Some("custom_loopback"), Some("loopback"))`）
pub fn infer_vendor_and_region(
    protocol: ProviderProtocolFamily,
    gateway_preset: Option<LocalGatewayPreset>,
    base_url: &str,
) -> (Option<&'static str>, Option<&'static str>) {
    if let Some((vendor, region)) = match_vendor_by_url(base_url)
        && vendor.legacy_protocol == Some(protocol)
    {
        return (Some(vendor.id), Some(region.id));
    }
    match protocol {
        ProviderProtocolFamily::OpenRouter => (Some("openrouter"), None),
        ProviderProtocolFamily::TypeSafe => (Some("typesafe"), None),
        ProviderProtocolFamily::GeminiNative => (Some("gemini"), None),
        ProviderProtocolFamily::DashScope => (Some("dashscope"), None),
        ProviderProtocolFamily::OpenAiCompat => (Some("custom_openai_compat"), None),
        ProviderProtocolFamily::DoubaoWs => (Some("doubao"), None),
        ProviderProtocolFamily::EdgeTts => (Some("edge_tts"), None),
        ProviderProtocolFamily::GptSovits => (Some("gpt_sovits"), None),
        ProviderProtocolFamily::Deepgram => (Some("deepgram"), None),
        ProviderProtocolFamily::FishAudio => (Some("fish_audio"), None),
        ProviderProtocolFamily::ElevenLabs => (Some("elevenlabs"), None),
        ProviderProtocolFamily::AssemblyAi => (Some("assemblyai"), None),
        ProviderProtocolFamily::LocalGateway => match gateway_preset {
            Some(LocalGatewayPreset::Magpie) => (Some("magpie"), None),
            Some(LocalGatewayPreset::Ollama) => (Some("ollama"), None),
            Some(LocalGatewayPreset::OneApi) => (Some("one_api"), None),
            Some(LocalGatewayPreset::CustomLoopback) | None => (Some("custom_loopback"), None),
        },
    }
}

/// 严格校验 `(vendor_id, region_id)` 是否合法：
/// - `vendor_id` 必须精确匹配目录 [`VENDORS`] 中已登记的厂商 ID（不允许空串或多余空白）；
/// - 若填写了 `region_id`，则该厂商必须声明区域表且 `region_id` 精确属于该表。
pub fn validate_vendor_and_region(vendor_id: &str, region_id: Option<&str>) -> Result<(), String> {
    if vendor_id.is_empty() {
        return Err("供应商厂商标识（vendor_id）不能为空".into());
    }
    let Some(vendor) = VENDORS.iter().find(|v| v.id == vendor_id) else {
        return Err(format!("未知的 AI 供应商厂商标识：{vendor_id}"));
    };
    if let Some(region_id) = region_id {
        if region_id.is_empty() {
            return Err("供应商区域标识（region_id）不能为空".into());
        }
        if vendor.regions.is_empty() {
            return Err(format!(
                "厂商 {} 不声明固定区域，不能设置 region_id（收到：{region_id}）",
                vendor.id
            ));
        }
        if !vendor.regions.iter().any(|r| r.id == region_id) {
            return Err(format!("厂商 {} 不支持区域标识：{region_id}", vendor.id));
        }
    }
    Ok(())
}

/// 对照供应商的 `protocol` 与 `base_url` 严格校验显式指定的 `(vendor_id, region_id)`：
/// 1. 先执行 [`validate_vendor_and_region`]（确认厂商存在、若填 `region_id` 则必属该厂商区域表且无区域厂商必为 `None`）；
/// 2. 要求 `vendor.legacy_protocol == Some(protocol)`（禁止跨协议或非账本内置引擎厂商误绑）；
/// 3. 若传入 `Some(rid)`，要求 `base_url` 经安全解析后的归一化源站与路径前缀命中该 `region` 的任意端点（或源站命中 `extra_allowed_origins`），
///    保证同源多路径区域（如智谱 `api`/`coding`、火山方舟 `api`/`coding`/`agent`）也能严格区分。
pub fn validate_vendor_region_for_provider(
    vendor_id: &str,
    region_id: Option<&str>,
    protocol: ProviderProtocolFamily,
    base_url: &str,
) -> Result<(), String> {
    validate_vendor_and_region(vendor_id, region_id)?;
    let vendor = VENDORS
        .iter()
        .find(|v| v.id == vendor_id)
        .expect("validate_vendor_and_region 已保证厂商存在");
    if vendor.legacy_protocol != Some(protocol) {
        return match vendor.legacy_protocol {
            Some(expected) => Err(format!(
                "厂商 {} 仅支持协议 {}，与当前协议 {} 不匹配",
                vendor.id,
                expected.as_str(),
                protocol.as_str()
            )),
            None => Err(format!(
                "厂商 {} 不支持作为 {} 协议账本供应商",
                vendor.id,
                protocol.as_str()
            )),
        };
    }
    if let Some(rid) = region_id {
        let region = vendor
            .regions
            .iter()
            .find(|r| r.id == rid)
            .expect("validate_vendor_and_region 已保证区域存在");
        let parsed = parse_catalog_url(base_url).ok_or_else(|| {
            format!(
                "供应商地址无法解析或包含不安全成分，不能匹配厂商 {} 区域 {rid}",
                vendor.id
            )
        })?;
        if !region_matches_url(&parsed, region, vendor.is_local) {
            return Err(format!(
                "供应商地址源站或路径与厂商 {} 区域 {rid} 允许的端点不匹配",
                vendor.id
            ));
        }
    }
    Ok(())
}

/// 返回版本化的只读目录快照（零分配、零 I/O）。
pub const fn catalog_snapshot() -> CatalogSnapshot {
    CatalogSnapshot {
        version: CATALOG_VERSION,
        vendors: VENDORS,
        slots: SLOTS,
        wires: ALL_WIRES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::ModelCapability;
    use crate::registry::ModelSlotKind;
    use std::collections::HashSet;

    #[test]
    fn vendor_region_slot_and_wire_ids_are_unique_and_nonempty() {
        let mut vendor_ids = HashSet::new();
        for vendor in vendors() {
            assert!(!vendor.id.is_empty());
            assert!(!vendor.name.is_empty());
            assert!(
                vendor_ids.insert(vendor.id),
                "重复的 vendor.id: {}",
                vendor.id
            );

            let mut region_ids = HashSet::new();
            for region in vendor.regions {
                assert!(!region.id.is_empty());
                assert!(!region.label.is_empty());
                assert!(
                    region_ids.insert(region.id),
                    "厂商 {} 存在重复的 region.id: {}",
                    vendor.id,
                    region.id
                );
            }

            let mut model_ids = HashSet::new();
            for model in vendor.static_models {
                assert!(!model.id.is_empty());
                assert!(!model.label.is_empty());
                assert!(
                    model_ids.insert(model.id),
                    "厂商 {} 存在重复的 static_model.id: {}",
                    vendor.id,
                    model.id
                );
                for &cap in model.capabilities {
                    let parsed: Result<ModelCapability, _> =
                        serde_json::from_value(serde_json::Value::String(cap.to_owned()));
                    assert!(
                        parsed.is_ok(),
                        "厂商 {} 模型 {} 包含非法能力标签: {cap}",
                        vendor.id,
                        model.id
                    );
                }
            }
        }

        let mut slot_ids = HashSet::new();
        for slot in slots() {
            assert!(!slot.id.is_empty());
            assert!(!slot.label.is_empty());
            assert!(!slot.accepted_wires.is_empty());
            assert!(slot_ids.insert(slot.id), "重复的 slot.id: {}", slot.id);
        }
        assert_eq!(slots().len(), 8);

        let mut wire_names = HashSet::new();
        for wire in wires() {
            assert!(
                wire_names.insert(wire.as_str()),
                "重复的 wire: {}",
                wire.as_str()
            );
        }
        assert_eq!(wires().len(), 19);

        let doubao = find_vendor("doubao").expect("doubao 厂商必须存在");
        let doubao_wires: Vec<WireKind> = doubao
            .regions
            .iter()
            .flat_map(|r| r.endpoints.iter().map(|ep| ep.wire))
            .collect();
        assert_eq!(
            doubao_wires,
            vec![WireKind::DoubaoAsrWs, WireKind::DoubaoTtsWs]
        );
        assert!(WireKind::DoubaoAsrWs.is_websocket());
        assert!(WireKind::DoubaoTtsWs.is_websocket());
    }

    #[test]
    fn all_catalog_urls_follow_tls_and_loopback_rules() {
        for vendor in vendors() {
            assert!(
                vendor.keys_url.is_none(),
                "当前目录禁止配置外部 keys_url（避免死链或推广参数风险）: {}",
                vendor.id
            );
            assert_eq!(
                vendor.auth_scheme,
                vendor
                    .legacy_protocol
                    .map(ProviderProtocolFamily::auth_header_scheme),
                "厂商 {} 的 auth_scheme 必须与 legacy_protocol 唯一确定的单鉴权头方案严格一致",
                vendor.id
            );

            for region in vendor.regions {
                for ep in region.endpoints {
                    let parsed = Url::parse(ep.base_url).unwrap_or_else(|e| {
                        panic!(
                            "厂商 {} 端点 URL 无法解析 ({}): {e}",
                            vendor.id, ep.base_url
                        )
                    });
                    assert!(parsed.username().is_empty() && parsed.password().is_none());
                    assert!(parsed.query().is_none() && parsed.fragment().is_none());
                    let host = parsed.host_str().expect("URL 必须包含主机名");

                    if vendor.is_local {
                        assert_eq!(
                            parsed.scheme(),
                            "http",
                            "本地厂商 {} 必须使用 http:// 回环地址，实际: {}",
                            vendor.id,
                            ep.base_url
                        );
                        assert!(
                            is_loopback_host(host),
                            "本地厂商 {} 必须指向回环主机，实际: {}",
                            vendor.id,
                            ep.base_url
                        );
                    } else if ep.wire.is_websocket() {
                        assert_eq!(
                            parsed.scheme(),
                            "wss",
                            "非本地 WebSocket 端点 {} 必须使用 wss://，实际: {}",
                            vendor.id,
                            ep.base_url
                        );
                        assert!(!is_loopback_host(host));
                    } else {
                        assert_eq!(
                            parsed.scheme(),
                            "https",
                            "非本地 HTTP 端点 {} 必须使用 https://，实际: {}",
                            vendor.id,
                            ep.base_url
                        );
                        assert!(!is_loopback_host(host));
                    }
                }

                for &origin in region.extra_allowed_origins {
                    let parsed = Url::parse(origin).unwrap_or_else(|e| {
                        panic!(
                            "厂商 {} extra_allowed_origins 无法解析 ({origin}): {e}",
                            vendor.id
                        )
                    });
                    assert!(parsed.username().is_empty() && parsed.password().is_none());
                    assert!(parsed.query().is_none() && parsed.fragment().is_none());
                    let host = parsed.host_str().expect("origin 必须包含主机名");
                    if vendor.is_local {
                        assert_eq!(parsed.scheme(), "http");
                        assert!(is_loopback_host(host));
                    } else {
                        assert_eq!(parsed.scheme(), "https");
                        assert!(!is_loopback_host(host));
                    }
                }
            }
        }
    }

    #[test]
    fn eight_slots_match_catalog_and_contract_admission_matrix() {
        use ProviderProtocolFamily::{
            AssemblyAi, DashScope, Deepgram, DoubaoWs, EdgeTts, ElevenLabs, FishAudio,
            GeminiNative, GptSovits, LocalGateway, OpenAiCompat, OpenRouter, TypeSafe,
        };

        let expected: &[(&str, ModelSlotKind, &[ProviderProtocolFamily], bool)] = &[
            (
                "draw_image",
                ModelSlotKind::DrawImage,
                &[
                    OpenRouter,
                    DashScope,
                    OpenAiCompat,
                    GeminiNative,
                    LocalGateway,
                ],
                false,
            ),
            (
                "draw_text",
                ModelSlotKind::DrawText,
                &[
                    OpenRouter,
                    DashScope,
                    OpenAiCompat,
                    GeminiNative,
                    LocalGateway,
                ],
                true,
            ),
            (
                "laser_feedback",
                ModelSlotKind::LaserFeedback,
                &[OpenRouter, TypeSafe, LocalGateway],
                false,
            ),
            (
                "voice_llm",
                ModelSlotKind::VoiceLlm,
                &[OpenRouter, DashScope, OpenAiCompat, LocalGateway],
                true,
            ),
            (
                "voice_vision",
                ModelSlotKind::VoiceVision,
                &[OpenRouter, DashScope, OpenAiCompat, LocalGateway],
                false,
            ),
            (
                "voice_tts",
                ModelSlotKind::VoiceTts,
                &[
                    DashScope,
                    OpenAiCompat,
                    LocalGateway,
                    DoubaoWs,
                    EdgeTts,
                    GptSovits,
                    FishAudio,
                    Deepgram,
                    ElevenLabs,
                ],
                false,
            ),
            (
                "voice_asr",
                ModelSlotKind::VoiceAsr,
                &[OpenAiCompat, LocalGateway, DoubaoWs, Deepgram, AssemblyAi],
                false,
            ),
            (
                "voice_jev",
                ModelSlotKind::VoiceJev,
                &[OpenRouter, TypeSafe, LocalGateway],
                false,
            ),
        ];

        assert_eq!(slots().len(), expected.len());
        for &(slot_id, kind, expected_protocols, expects_fallback) in expected {
            assert_eq!(slot_id, kind.as_str());
            assert_eq!(kind.allows_fallback(), expects_fallback);

            let slot = find_slot(slot_id).expect("槽位必须存在");
            assert_eq!(
                slot.accepted_legacy_protocols, expected_protocols,
                "槽位 {slot_id} 的 accepted_legacy_protocols 与现行准入矩阵不一致"
            );

            if expects_fallback {
                assert!(
                    slot.policies
                        .contains(&SlotPolicy::SupportsSingleLayerFallback)
                );
                assert!(!slot.policies.contains(&SlotPolicy::NoFallback));
            } else {
                assert!(slot.policies.contains(&SlotPolicy::NoFallback));
                assert!(
                    !slot
                        .policies
                        .contains(&SlotPolicy::SupportsSingleLayerFallback)
                );
            }
        }

        // TypeSafe 仅限决策槽，DoubaoWs 仅限 voice_asr / voice_tts，EdgeTts / GptSovits 仅限 voice_tts
        for slot in slots() {
            assert_eq!(
                slot.accepted_legacy_protocols.contains(&TypeSafe),
                matches!(slot.id, "laser_feedback" | "voice_jev"),
                "TypeSafe 仅允许绑定到决策槽位，误放行槽位: {}",
                slot.id
            );
            assert_eq!(
                slot.accepted_legacy_protocols.contains(&DoubaoWs),
                matches!(slot.id, "voice_asr" | "voice_tts"),
                "DoubaoWs 仅允许绑定到语音识别与合成槽位，误放行槽位: {}",
                slot.id
            );
            assert_eq!(
                slot.accepted_legacy_protocols.contains(&EdgeTts),
                slot.id == "voice_tts",
                "EdgeTts 仅允许绑定到 voice_tts，误放行槽位: {}",
                slot.id
            );
            assert_eq!(
                slot.accepted_legacy_protocols.contains(&GptSovits),
                slot.id == "voice_tts",
                "GptSovits 仅允许绑定到 voice_tts，误放行槽位: {}",
                slot.id
            );
        }

        // voice_asr 排除 DashScope（n240），豆包线型精确拆分到 voice_asr / voice_tts
        let asr = slot_spec(ModelSlotKind::VoiceAsr);
        let tts = slot_spec(ModelSlotKind::VoiceTts);
        let draw_image = slot_spec(ModelSlotKind::DrawImage);
        let laser_feedback = slot_spec(ModelSlotKind::LaserFeedback);
        let voice_jev = slot_spec(ModelSlotKind::VoiceJev);

        assert!(!asr.accepted_legacy_protocols.contains(&DashScope));
        assert!(asr.accepted_wires.contains(&WireKind::DoubaoAsrWs));
        assert!(!asr.accepted_wires.contains(&WireKind::DoubaoTtsWs));
        assert!(tts.accepted_wires.contains(&WireKind::DoubaoTtsWs));
        assert!(!tts.accepted_wires.contains(&WireKind::DoubaoAsrWs));

        assert!(asr.policies.contains(&SlotPolicy::NoChatOnlyGateway));
        assert!(tts.policies.contains(&SlotPolicy::NoChatOnlyGateway));
        assert!(asr.policies.contains(&SlotPolicy::NoTokenPlanCredential));
        assert!(tts.policies.contains(&SlotPolicy::NoTokenPlanCredential));
        assert!(
            draw_image
                .policies
                .contains(&SlotPolicy::NoTokenPlanCredential)
        );
        assert!(
            laser_feedback
                .policies
                .contains(&SlotPolicy::OfficialOrLoopbackOnly)
        );
        assert!(
            voice_jev
                .policies
                .contains(&SlotPolicy::OfficialOrLoopbackOnly)
        );
    }

    #[test]
    fn suggest_vendors_by_key_prefix_is_offline_and_specificity_ordered() {
        assert!(suggest_vendors_by_key_prefix("").is_empty());
        assert!(suggest_vendors_by_key_prefix("   ").is_empty());
        assert!(suggest_vendors_by_key_prefix("sk").is_empty());
        assert!(suggest_vendors_by_key_prefix("sk-").is_empty());
        assert!(suggest_vendors_by_key_prefix("unknown-token").is_empty());
        assert!(suggest_vendors_by_key_prefix("sk-or-v1 bad space").is_empty());

        let ids = |raw: &str| -> Vec<&'static str> {
            suggest_vendors_by_key_prefix(raw)
                .into_iter()
                .map(|v| v.id)
                .collect()
        };

        assert_eq!(ids("sk-or-v1-demo123"), vec!["openrouter"]);
        assert_eq!(ids("  sk-or-v1-demo123  "), vec!["openrouter"]);
        assert_eq!(ids("sk-sp-demo123"), vec!["dashscope"]);
        assert_eq!(ids("sk-proj-demo123"), vec!["openai"]);
        assert_eq!(ids("AIzaSyDemo123"), vec!["gemini"]);
        assert_eq!(ids("xai-demo1234"), vec!["xai"]);
        assert_eq!(ids("gsk_demo1234"), vec!["groq"]);
        assert_eq!(
            ids("sk-demo1234"),
            vec!["openai", "dashscope", "siliconflow"]
        );
    }

    #[test]
    fn match_vendor_by_url_covers_known_endpoints_and_rejects_unsafe_or_unknown() {
        let hit =
            |url: &str| match_vendor_by_url(url).map(|(vendor, region)| (vendor.id, region.id));

        assert_eq!(
            hit("https://openrouter.ai/api/v1"),
            Some(("openrouter", "default"))
        );
        assert_eq!(
            hit("https://openrouter.ai/api/v1/chat/completions"),
            Some(("openrouter", "default"))
        );
        assert_eq!(
            hit("https://openrouter.ai/api/alpha/decisions"),
            Some(("openrouter", "default"))
        );
        assert_eq!(
            hit("https://OPENROUTER.AI:443/api/v1"),
            Some(("openrouter", "default"))
        );

        assert_eq!(
            hit("https://api.typesafe.ai/v1"),
            Some(("typesafe", "default"))
        );
        assert_eq!(
            hit("https://api.typesafe.ai/v1/systemone"),
            Some(("typesafe", "default"))
        );
        assert_eq!(
            hit("https://api.typesafe.ai"),
            Some(("typesafe", "default"))
        );

        assert_eq!(
            hit("https://dashscope.aliyuncs.com"),
            Some(("dashscope", "cn_beijing"))
        );
        assert_eq!(
            hit("https://dashscope.aliyuncs.com/compatible-mode/v1"),
            Some(("dashscope", "cn_beijing"))
        );
        assert_eq!(
            hit("https://dashscope.aliyuncs.com/api/v1/services/aigc/image-generation/generation"),
            Some(("dashscope", "cn_beijing"))
        );
        assert_eq!(
            hit("https://maas.qianwenaiapi.com/api/v1"),
            Some(("dashscope", "cn_qianwen_maas"))
        );
        assert_eq!(
            hit("https://dashscope-intl.aliyuncs.com/compatible-mode/v1"),
            Some(("dashscope", "intl_singapore"))
        );
        assert_eq!(
            hit("https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1"),
            Some(("dashscope", "intl_singapore"))
        );
        assert_eq!(
            hit("https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"),
            Some(("dashscope", "token_plan"))
        );
        assert_eq!(
            hit("https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"),
            Some(("dashscope", "token_plan"))
        );

        assert_eq!(
            hit("https://generativelanguage.googleapis.com/v1beta/models?pageSize=1"),
            Some(("gemini", "default"))
        );
        assert_eq!(
            hit("https://api.siliconflow.cn/v1/audio/speech"),
            Some(("siliconflow", "cn"))
        );
        assert_eq!(
            hit("https://api.siliconflow.com/v1/chat/completions"),
            Some(("siliconflow", "intl"))
        );
        assert_eq!(
            hit("wss://openspeech.bytedance.com/api/v3/tts/bidirection"),
            Some(("doubao", "default"))
        );
        assert_eq!(
            hit("wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1"),
            Some(("edge_tts", "default"))
        );

        assert_eq!(
            hit("http://127.0.0.1:3425/v1"),
            Some(("magpie", "loopback"))
        );
        assert_eq!(
            hit("http://localhost:3425/v1/models?kind=image"),
            Some(("magpie", "loopback"))
        );
        assert_eq!(hit("http://[::1]:11434/v1"), Some(("ollama", "loopback")));
        assert_eq!(
            hit("http://127.0.0.1:3000/v1"),
            Some(("one_api", "loopback"))
        );
        assert_eq!(
            hit("http://127.0.0.1:8080/v1"),
            Some(("custom_loopback", "loopback"))
        );
        assert_eq!(
            hit("http://127.0.0.1:1234/v1"),
            Some(("custom_loopback", "loopback"))
        );
        assert_eq!(
            hit("http://127.0.0.1:18090/v1"),
            Some(("local_onejev", "loopback"))
        );
        assert_eq!(
            hit("http://127.0.0.1:18090/v1/systemone"),
            Some(("local_onejev", "loopback"))
        );
        assert_eq!(
            hit("http://127.0.0.1:9880/tts"),
            Some(("gpt_sovits", "loopback"))
        );

        // 未知、降级协议、错端口、伪域名、内嵌凭据、查询带密钥、路径穿越一律返 None
        for bad in [
            "",
            "   ",
            "https://unknown.example/v1",
            "http://openrouter.ai/api/v1",
            "https://openrouter.ai:8443/api/v1",
            "https://openrouter.ai.evil.example/api/v1",
            "https://user:pass@openrouter.ai/api/v1",
            "https://openrouter.ai/api/v1?key=demo123",
            "https://openrouter.ai/api/v1?api-key=demo123",
            "https://openrouter.ai/api/v1?API-KEY=demo123",
            "https://api.openai.com/v1?api-key=demo123",
            "https://openrouter.ai/api/v1#frag",
            "https://openrouter.ai/api/v1/../models",
            "https://openrouter.ai/api/v10",
            "http://127.0.0.1:9999/v1",
            "ftp://openrouter.ai/api/v1",
        ] {
            assert_eq!(hit(bad), None, "预期返回 None: {bad:?}");
        }
    }

    #[test]
    fn catalog_snapshot_serializes_cleanly_with_expected_wire_names() {
        let snapshot = catalog_snapshot();
        assert_eq!(snapshot.version, 1);
        assert_eq!(snapshot.vendors.len(), 28);
        assert_eq!(snapshot.slots.len(), 8);
        assert_eq!(snapshot.wires.len(), 19);

        let value =
            serde_json::to_value(snapshot).expect("CatalogSnapshot 必须能完整序列化为 JSON");
        assert_eq!(value["version"], 1);
        assert_eq!(value["vendors"].as_array().map(Vec::len), Some(28));
        assert_eq!(value["slots"].as_array().map(Vec::len), Some(8));
        assert_eq!(value["wires"].as_array().map(Vec::len), Some(19));

        // 核验全部枚举的显式 snake_case 序列化名
        assert_eq!(
            value["wires"],
            serde_json::json!([
                "openai_chat",
                "openai_images",
                "gemini_generate",
                "dashscope_async_image",
                "openai_speech",
                "openai_transcribe",
                "dashscope_tts",
                "dashscope_asr",
                "doubao_asr_ws",
                "doubao_tts_ws",
                "edge_tts",
                "deepgram_asr_ws",
                "fish_tts",
                "deepgram_tts",
                "elevenlabs_tts",
                "assemblyai_asr_ws",
                "local_engine",
                "decide_openrouter",
                "decide_systemone"
            ])
        );

        assert_eq!(
            serde_json::to_value([KeyShape::ApiKey, KeyShape::AppIdAndToken, KeyShape::None])
                .unwrap(),
            serde_json::json!(["api_key", "app_id_and_token", "none"])
        );
        assert_eq!(
            serde_json::to_value([
                ModelDiscoveryMode::OpenAiModels,
                ModelDiscoveryMode::MagpieModelsWithImageKind,
                ModelDiscoveryMode::GeminiPagedModels,
                ModelDiscoveryMode::OllamaTags,
                ModelDiscoveryMode::StaticList,
                ModelDiscoveryMode::None,
            ])
            .unwrap(),
            serde_json::json!([
                "openai_models",
                "magpie_models_with_image_kind",
                "gemini_paged_models",
                "ollama_tags",
                "static_list",
                "none"
            ])
        );
        assert_eq!(
            serde_json::to_value([
                SlotPolicy::OfficialOrLoopbackOnly,
                SlotPolicy::NoChatOnlyGateway,
                SlotPolicy::NoTokenPlanCredential,
                SlotPolicy::NoFallback,
                SlotPolicy::SupportsSingleLayerFallback,
            ])
            .unwrap(),
            serde_json::json!([
                "official_or_loopback_only",
                "no_chat_only_gateway",
                "no_token_plan_credential",
                "no_fallback",
                "supports_single_layer_fallback"
            ])
        );

        // 核验核心厂商查找与关键安全属性
        let ts = find_vendor("typesafe").unwrap();
        assert!(ts.official_only);
        assert_eq!(ts.legacy_protocol, Some(ProviderProtocolFamily::TypeSafe));
        assert_eq!(ts.discovery, ModelDiscoveryMode::OpenAiModels);
        assert_eq!(ts.auth_scheme, Some(AuthHeaderScheme::AuthorizationBearer));
        assert_eq!(
            ts.static_models.iter().map(|m| m.id).collect::<Vec<_>>(),
            [
                "jev-latest",
                "jev-preview",
                "jev-1.16.0",
                "jev-1.14.0",
                "jev-1.13.0"
            ]
        );
        for model in ts.static_models {
            assert!(model.capabilities.is_empty());
            assert!(validate_official_typesafe_jev_model(model.id).is_ok());
        }

        let gemini = find_vendor("gemini").unwrap();
        assert_eq!(gemini.auth_scheme, Some(AuthHeaderScheme::XGoogApiKey));

        let doubao = find_vendor("doubao").unwrap();
        assert_eq!(doubao.key_shape, KeyShape::AppIdAndToken);
        assert_eq!(
            doubao.legacy_protocol,
            Some(ProviderProtocolFamily::DoubaoWs)
        );
        assert_eq!(
            doubao.auth_scheme,
            Some(AuthHeaderScheme::DoubaoApiKeyOrPair)
        );

        let edge_tts = find_vendor("edge_tts").unwrap();
        assert_eq!(edge_tts.key_shape, KeyShape::None);
        assert_eq!(
            edge_tts.legacy_protocol,
            Some(ProviderProtocolFamily::EdgeTts)
        );
        assert_eq!(edge_tts.auth_scheme, Some(AuthHeaderScheme::None));
        assert!(edge_tts.official_only);

        let gpt_sovits = find_vendor("gpt_sovits").unwrap();
        assert_eq!(gpt_sovits.key_shape, KeyShape::ApiKey);
        assert_eq!(
            gpt_sovits.legacy_protocol,
            Some(ProviderProtocolFamily::GptSovits)
        );
        assert_eq!(
            gpt_sovits.auth_scheme,
            Some(AuthHeaderScheme::AuthorizationBearer)
        );

        let speech = find_vendor("local_speech").unwrap();
        assert!(speech.is_local);
        assert!(speech.regions.is_empty());
        assert!(!speech.static_models.is_empty());

        assert_eq!(find_vendor("nonexistent"), None);
        assert_eq!(find_slot("nonexistent"), None);
    }

    #[test]
    fn deepgram_and_fish_audio_only_reach_official_hosts_with_known_models() {
        use ModelSlotKind::{VoiceAsr, VoiceTts};
        use ProviderProtocolFamily::{Deepgram, FishAudio};

        // 官方地址的各种写法都归一到同一个完整端点；回环测试地址补齐路径
        for (slot, protocol, base, model, effective) in [
            (
                VoiceAsr,
                Deepgram,
                "wss://api.deepgram.com",
                "nova-3",
                DEEPGRAM_LISTEN_URL,
            ),
            (
                VoiceAsr,
                Deepgram,
                "wss://api.deepgram.com/v1/listen",
                "nova-2",
                DEEPGRAM_LISTEN_URL,
            ),
            (
                VoiceAsr,
                Deepgram,
                "ws://127.0.0.1:9/v1",
                "nova-2",
                "ws://127.0.0.1:9/v1/listen",
            ),
            (
                VoiceTts,
                FishAudio,
                "https://api.fish.audio/v1",
                "s3-pro-free",
                FISH_AUDIO_TTS_URL,
            ),
            (
                VoiceTts,
                FishAudio,
                "http://127.0.0.1:9",
                "s3-pro",
                "http://127.0.0.1:9/v1/tts",
            ),
        ] {
            validate_slot_admission(slot, protocol, base, model).unwrap();
            assert_eq!(
                resolve_slot_effective_url(slot, protocol, base, model).unwrap(),
                effective
            );
            assert_eq!(
                crate::url::compute_binding_scope(protocol, base).unwrap(),
                crate::url::compute_effective_request_scope(protocol, effective).unwrap(),
                "保存的地址与真正请求的地址必须属于同一凭据范围: {base}"
            );
        }
        for (slot, protocol, base) in [
            (VoiceAsr, Deepgram, "wss://api.deepgram.com.evil.example"),
            (VoiceAsr, Deepgram, "wss://api.deepgram.com:8443"),
            (VoiceAsr, Deepgram, "https://api.deepgram.com.evil.example"),
            (VoiceTts, Deepgram, "http://api.deepgram.com"),
            (VoiceAsr, Deepgram, "ws://api.deepgram.com"),
            (VoiceTts, FishAudio, "https://fish.audio.evil.example"),
            (VoiceTts, FishAudio, "http://api.fish.audio"),
            (VoiceTts, FishAudio, "http://192.168.1.2"),
        ] {
            let model = if protocol == Deepgram {
                "nova-2"
            } else {
                "s3-pro-free"
            };
            assert!(
                validate_slot_admission(slot, protocol, base, model).is_err(),
                "{base}"
            );
        }
        for (slot, model) in [(VoiceTts, "nova-2"), (VoiceAsr, "aura-2-thalia-en")] {
            assert!(
                validate_slot_admission(slot, Deepgram, "wss://api.deepgram.com/v1/listen", model)
                    .is_err(),
                "识别与朗读模型不能选反: {model}"
            );
        }
        let err =
            validate_slot_admission(VoiceTts, FishAudio, "https://api.fish.audio", "s3-pro-fre")
                .unwrap_err();
        assert!(err.contains("扣费"), "未知模型必须在发网前拦下: {err}");
    }

    #[test]
    fn deepgram_listen_and_speak_share_one_credential_scope() {
        use crate::url::{compute_binding_scope, compute_effective_request_scope};
        use ProviderProtocolFamily::Deepgram;

        // 已有用户按识别地址存了密钥，指纹必须保持 wss 源不变，换到朗读不用重填。
        let official = compute_binding_scope(Deepgram, DEEPGRAM_LISTEN_URL).unwrap();
        assert_eq!(official.canonical_origin, "wss://api.deepgram.com:443");
        assert_eq!(official.approved_service_path_prefix, "");
        for (base, listen, speak) in [
            (
                "wss://api.deepgram.com/v1/listen",
                DEEPGRAM_LISTEN_URL,
                DEEPGRAM_SPEAK_URL,
            ),
            (
                "https://api.deepgram.com/v1/speak",
                DEEPGRAM_LISTEN_URL,
                DEEPGRAM_SPEAK_URL,
            ),
            (
                "https://api.deepgram.com",
                DEEPGRAM_LISTEN_URL,
                DEEPGRAM_SPEAK_URL,
            ),
            (
                "ws://127.0.0.1:9/v1/listen",
                "ws://127.0.0.1:9/v1/listen",
                "http://127.0.0.1:9/v1/speak",
            ),
            (
                "http://127.0.0.1:9",
                "ws://127.0.0.1:9/v1/listen",
                "http://127.0.0.1:9/v1/speak",
            ),
        ] {
            let saved = compute_binding_scope(Deepgram, base).unwrap();
            for (slot, model, effective) in [
                (ModelSlotKind::VoiceAsr, "nova-2", listen),
                (ModelSlotKind::VoiceTts, "aura-2-thalia-en", speak),
            ] {
                assert_eq!(
                    resolve_slot_effective_url(slot, Deepgram, base, model).unwrap(),
                    effective,
                    "{base}"
                );
                assert_eq!(
                    compute_effective_request_scope(Deepgram, effective).unwrap(),
                    saved,
                    "{base} → {effective}"
                );
            }
        }
        assert_ne!(
            compute_binding_scope(Deepgram, "ws://127.0.0.1:9").unwrap(),
            official
        );
    }

    #[test]
    fn elevenlabs_and_assemblyai_only_reach_official_hosts_in_their_own_slot() {
        use crate::url::{compute_binding_scope, compute_effective_request_scope};
        use ModelSlotKind::{VoiceAsr, VoiceTts};
        use ProviderProtocolFamily::{AssemblyAi, ElevenLabs};

        let speech = |root: &str| format!("{root}/v1/text-to-speech");
        for (slot, protocol, base, effective) in [
            (
                VoiceTts,
                ElevenLabs,
                "https://api.elevenlabs.io",
                speech(ELEVENLABS_API_URL),
            ),
            (
                VoiceTts,
                ElevenLabs,
                "https://api.elevenlabs.io/v1",
                speech(ELEVENLABS_API_URL),
            ),
            (
                VoiceTts,
                ElevenLabs,
                "http://127.0.0.1:9",
                speech("http://127.0.0.1:9"),
            ),
            (
                VoiceAsr,
                AssemblyAi,
                "wss://streaming.assemblyai.com",
                ASSEMBLYAI_STREAM_URL.to_owned(),
            ),
            (
                VoiceAsr,
                AssemblyAi,
                "https://api.assemblyai.com/v2/transcript",
                ASSEMBLYAI_STREAM_URL.to_owned(),
            ),
            (
                VoiceAsr,
                AssemblyAi,
                "http://127.0.0.1:9",
                "ws://127.0.0.1:9/v3/ws".to_owned(),
            ),
            (
                VoiceAsr,
                AssemblyAi,
                "ws://127.0.0.1:9/v3/ws",
                "ws://127.0.0.1:9/v3/ws".to_owned(),
            ),
        ] {
            let model = "some-model";
            assert_eq!(
                resolve_slot_effective_url(slot, protocol, base, model).unwrap(),
                effective
            );
            assert_eq!(
                compute_binding_scope(protocol, base).unwrap(),
                compute_effective_request_scope(protocol, &effective).unwrap(),
                "{base}"
            );
        }
        assert_eq!(
            compute_binding_scope(ElevenLabs, "https://api.elevenlabs.io").unwrap(),
            compute_effective_request_scope(
                ElevenLabs,
                &elevenlabs_voices_url("https://api.elevenlabs.io").unwrap()
            )
            .unwrap()
        );
        for (slot, protocol, base) in [
            (VoiceAsr, ElevenLabs, "https://api.elevenlabs.io"),
            (
                VoiceTts,
                ElevenLabs,
                "https://api.elevenlabs.io.evil.example",
            ),
            (VoiceTts, ElevenLabs, "https://api.elevenlabs.io:8443"),
            (VoiceTts, ElevenLabs, "http://api.elevenlabs.io"),
            (VoiceTts, ElevenLabs, "wss://api.elevenlabs.io"),
            (VoiceTts, AssemblyAi, "wss://streaming.assemblyai.com"),
            (VoiceAsr, AssemblyAi, "wss://api.assemblyai.com"),
            (VoiceAsr, AssemblyAi, "ws://streaming.assemblyai.com"),
            (
                VoiceAsr,
                AssemblyAi,
                "wss://streaming.assemblyai.com.evil.example",
            ),
        ] {
            assert!(
                validate_slot_admission(slot, protocol, base, "some-model").is_err(),
                "{slot:?} {base}"
            );
        }
        // 真正请求的地址末段是音色 ID，换音色不能变成另一个凭据范围
        assert_eq!(
            compute_binding_scope(ElevenLabs, "https://api.elevenlabs.io").unwrap(),
            compute_effective_request_scope(
                ElevenLabs,
                &format!(
                    "{}/voice1?output_format=pcm_16000",
                    speech(ELEVENLABS_API_URL)
                )
            )
            .unwrap()
        );
        for bad in ["", "../v1/user", "abc/def", "a b", "音色", "abc?x=1"] {
            assert!(
                crate::url::validate_elevenlabs_voice_id(bad).is_err(),
                "{bad}"
            );
        }
        assert!(elevenlabs_voices_url("https://evil.example").is_err());
        // 停用日当天换成接替者
        let end = ELEVENLABS_PREMADE_VOICES_END_UNIX;
        assert_eq!(elevenlabs_default_voice_id(end - 1), "EXAVITQu4vr4xnSDxMaL");
        assert_eq!(elevenlabs_default_voice_id(end), "OZ0L6eISlOejga3XjDFt");
    }

    #[test]
    fn slot_spec_and_requires_no_token_plan_for_exhaust_all_eight_slots_and_thirteen_protocols() {
        use ModelSlotKind::{
            DrawImage, DrawText, LaserFeedback, VoiceAsr, VoiceJev, VoiceLlm, VoiceTts, VoiceVision,
        };
        use ProviderProtocolFamily::{
            AssemblyAi, DashScope, Deepgram, DoubaoWs, EdgeTts, ElevenLabs, FishAudio,
            GeminiNative, GptSovits, LocalGateway, OpenAiCompat, OpenRouter, TypeSafe,
        };

        const ALL_SLOTS: [ModelSlotKind; 8] = [
            DrawImage,
            DrawText,
            LaserFeedback,
            VoiceLlm,
            VoiceVision,
            VoiceTts,
            VoiceAsr,
            VoiceJev,
        ];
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

        for (idx, slot) in ALL_SLOTS.iter().copied().enumerate() {
            let spec = slot_spec(slot);
            assert_eq!(spec.id, slot.as_str());
            assert_eq!(spec, &SLOTS[idx]);
            assert_eq!(find_slot(slot.as_str()), Some(spec));

            for protocol in ALL_PROTOCOLS {
                let expected = matches!(slot, VoiceTts | VoiceAsr)
                    || (slot == DrawImage && protocol == DashScope);
                assert_eq!(
                    requires_no_token_plan_for(slot, protocol),
                    expected,
                    "requires_no_token_plan_for 偏离预期: ({slot:?}, {protocol:?})"
                );
            }
        }
    }

    #[test]
    fn validate_slot_admission_enforces_104_cell_matrix_and_c4_c5_token_plan_and_official_rules() {
        use ModelSlotKind::{
            DrawImage, DrawText, LaserFeedback, VoiceAsr, VoiceJev, VoiceLlm, VoiceTts, VoiceVision,
        };
        use ProviderProtocolFamily::{
            AssemblyAi, DashScope, Deepgram, DoubaoWs, EdgeTts, ElevenLabs, FishAudio,
            GeminiNative, GptSovits, LocalGateway, OpenAiCompat, OpenRouter, TypeSafe,
        };

        const ALL_SLOTS: [ModelSlotKind; 8] = [
            DrawImage,
            DrawText,
            LaserFeedback,
            VoiceLlm,
            VoiceVision,
            VoiceTts,
            VoiceAsr,
            VoiceJev,
        ];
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

        let sample_model =
            |protocol: ProviderProtocolFamily, slot: ModelSlotKind| match (protocol, slot) {
                (OpenRouter, LaserFeedback | VoiceJev) => "typesafe/jev-1.14",
                (TypeSafe, _) => "jev-latest",
                (GeminiNative, DrawImage) => "gemini-2.5-flash-image",
                (GeminiNative, _) => "gemini-2.5-flash",
                (DashScope, VoiceTts) => "qwen3-tts-flash",
                (DoubaoWs, VoiceAsr) => "volc.bigasr.sauc.duration",
                (DoubaoWs, _) => "seed-tts-2.0",
                (EdgeTts, _) => "edge-tts",
                (GptSovits, _) => "gpt-sovits",
                (Deepgram, VoiceTts) => "aura-2-thalia-en",
                (Deepgram, _) => "nova-2",
                (ElevenLabs, _) => "eleven_multilingual_v2",
                (AssemblyAi, _) => "assemblyai-stt-3-7-realtime-agent",
                (FishAudio, _) => "s3-pro-free",
                (_, VoiceTts) => "tts-1",
                (_, VoiceAsr) => "whisper-1",
                (DashScope, DrawImage) => "wan2.7-image",
                (_, DrawImage) => "gpt-image-1",
                _ => "gpt-4o-mini",
            };

        let mut allowed = 0usize;
        let mut rejected = 0usize;
        for protocol in ALL_PROTOCOLS {
            for slot in ALL_SLOTS {
                let model = sample_model(protocol, slot);
                let res =
                    validate_slot_admission(slot, protocol, protocol.default_base_url(), model);
                let should_allow = slot_spec(slot)
                    .accepted_legacy_protocols
                    .contains(&protocol);
                assert_eq!(
                    res.is_ok(),
                    should_allow,
                    "104 格准入矩阵失配 ({protocol:?} × {slot:?}, model={model}): {res:?}"
                );
                if should_allow {
                    allowed += 1;
                } else {
                    rejected += 1;
                }
            }
        }
        // 13 协议 × 8 槽位 = 104 格：既有 29 放行 + DoubaoWs(2) + Deepgram(2) + EdgeTts / GptSovits / FishAudio / ElevenLabs / AssemblyAi 各 1 = 38 放行 + 66 拒绝
        assert_eq!(allowed, 38);
        assert_eq!(rejected, 66);

        // 3 个新增语音协议的协议、TLS、official_only 与私网 HTTP 边界
        assert!(
            validate_slot_admission(
                VoiceAsr,
                DoubaoWs,
                "ws://127.0.0.1:9100/api/v3/sauc/bigmodel_async",
                "volc.bigasr.sauc.duration",
            )
            .is_ok()
        );
        assert!(
            validate_slot_admission(
                VoiceAsr,
                DoubaoWs,
                "ws://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
                "volc.bigasr.sauc.duration",
            )
            .is_err()
        );
        assert!(
            validate_slot_admission(
                VoiceAsr,
                DoubaoWs,
                "https://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
                "volc.bigasr.sauc.duration",
            )
            .is_err()
        );
        assert!(
            validate_slot_admission(VoiceTts, EdgeTts, "ws://127.0.0.1:9200/edge", "edge-tts")
                .is_ok()
        );
        for bad_edge in [
            "ws://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            "wss://relay.example.com/consumer/speech/synthesize/readaloud/edge/v1",
            "wss://speech.platform.bing.com:8443/consumer/speech/synthesize/readaloud/edge/v1",
            "wss://speech.platform.bing.com/other",
            "https://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
        ] {
            assert!(
                validate_slot_admission(VoiceTts, EdgeTts, bad_edge, "edge-tts").is_err(),
                "EdgeTts 必须拒绝非官方或非 wss 地址: {bad_edge}"
            );
        }
        for ok_sovits in [
            "http://127.0.0.1:9880",
            "http://127.0.0.1:9880/tts",
            "http://192.168.1.50:9880",
            "http://10.0.0.8:9881/tts",
            "http://100.64.0.10:9880",
            "http://[fd00::1]:9880",
            "https://clone.example.com/tenant-a",
        ] {
            assert!(
                validate_slot_admission(VoiceTts, GptSovits, ok_sovits, "gpt-sovits").is_ok(),
                "GptSovits 应放行回环/私网 http 与公网 https: {ok_sovits}"
            );
        }
        for bad_sovits in [
            "http://clone.example.com/tts",
            "http://8.8.8.8:9880/tts",
            "wss://127.0.0.1:9880/tts",
            "ws://127.0.0.1:9880/tts",
        ] {
            assert!(
                validate_slot_admission(VoiceTts, GptSovits, bad_sovits, "gpt-sovits").is_err(),
                "GptSovits 必须拒绝公网 http 或 ws 地址: {bad_sovits}"
            );
        }
        // 既有 HTTP 协议绝不放宽到局域网私网 http://
        assert!(
            validate_slot_admission(
                VoiceTts,
                OpenAiCompat,
                "http://192.168.1.50:8000/v1",
                "tts-1"
            )
            .is_err()
        );
        assert!(
            validate_slot_admission(
                VoiceLlm,
                LocalGateway,
                "http://192.168.1.50:3425/v1",
                "qwen2.5:7b"
            )
            .is_err()
        );

        // C4：voice_jev 严格仅允许官方 TypeSafe / OpenRouter 或本机回环，拒绝 OpenAiCompat / DashScope / GeminiNative 及非官方源站 / 错模型前缀
        for (protocol, url, model, expect_contains) in [
            (
                OpenAiCompat,
                "https://api.openai.com/v1",
                "typesafe/jev-1.14",
                "仅允许官方 TypeSafe、OpenRouter 或本机回环网关",
            ),
            (
                DashScope,
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "qwen-plus",
                "仅允许官方 TypeSafe、OpenRouter 或本机回环网关",
            ),
            (
                GeminiNative,
                "https://generativelanguage.googleapis.com",
                "gemini-2.5-flash",
                "暂不支持 Google Gemini 原生协议",
            ),
            (
                OpenRouter,
                "https://relay.example.com/api/v1",
                "typesafe/jev-1.14",
                "仅允许官方 https://openrouter.ai 源站",
            ),
            (
                OpenRouter,
                "https://openrouter.ai/api/v1",
                "google/gemini-2.5-flash",
                "OpenRouter 官方模型须以 typesafe/jev- 开头",
            ),
            (
                OpenRouter,
                "https://openrouter.ai/api/v1",
                "jev-latest",
                "OpenRouter 官方模型须以 typesafe/jev- 开头",
            ),
            (
                TypeSafe,
                "https://relay.example.com/v1",
                "jev-latest",
                "仅允许官方 https://api.typesafe.ai 源站",
            ),
            (
                TypeSafe,
                "https://api.typesafe.ai/v1",
                "typesafe/jev-1.14",
                "TypeSafe 官方直连模型须以 jev- 开头",
            ),
            (
                LocalGateway,
                "https://evil.example.com/v1",
                "onejev_1_6_4b",
                "仅允许本机回环地址",
            ),
        ] {
            let err = validate_slot_admission(VoiceJev, protocol, url, model).unwrap_err();
            assert!(
                err.contains(expect_contains),
                "C4 voice_jev ({protocol:?}, {url}, {model}) 期望包含 `{expect_contains}`，实际 `{err}`"
            );
            // 同步核对 laser_feedback 具有完全一致的官方/回环策略（除 GeminiNative 提示语不含语音前缀）
            assert!(
                validate_slot_admission(LaserFeedback, protocol, url, model).is_err(),
                "laser_feedback 应同步拒绝 ({protocol:?}, {url}, {model})"
            );
        }

        // C5：voice_tts / voice_asr 按协议族拒绝 OpenRouter（即便使用自定义中转 URL 亦被拦截）
        for slot in [VoiceTts, VoiceAsr] {
            for url in [
                "https://openrouter.ai/api/v1",
                "https://relay.example.com/api/v1",
            ] {
                let err = validate_slot_admission(slot, OpenRouter, url, "tts-1").unwrap_err();
                assert!(
                    err.contains("纯对话网关 OpenRouter"),
                    "C5 {slot:?} ({url}) 应按协议族拒 OpenRouter: {err}"
                );
            }
        }

        // voice_asr 拒绝 DashScope 及百炼兼容域名、-realtime / -filetrans 与纯对话网关
        for (protocol, url, model, expect_contains) in [
            (
                DashScope,
                "https://relay.example.com/compatible-mode/v1",
                "qwen3-asr-flash",
                "/audio/transcriptions",
            ),
            (
                OpenAiCompat,
                "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
                "whisper-1",
                "/audio/transcriptions",
            ),
            (
                OpenAiCompat,
                "https://api.openai.com/v1",
                "qwen3-asr-flash-realtime",
                "-realtime",
            ),
            (
                OpenAiCompat,
                "https://api.openai.com/v1",
                "paraformer-filetrans-v2",
                "-filetrans",
            ),
            (
                OpenAiCompat,
                "https://api.deepseek.com/v1",
                "whisper-1",
                "纯对话网关 DeepSeek 官方 API",
            ),
            (
                OpenAiCompat,
                "https://api.cline.bot/api/v1",
                "whisper-1",
                "纯对话网关 Cline (api.cline.bot)",
            ),
        ] {
            let err = validate_slot_admission(VoiceAsr, protocol, url, model).unwrap_err();
            assert!(
                err.contains(expect_contains),
                "voice_asr ({protocol:?}, {url}, {model}) 期望包含 `{expect_contains}`，实际 `{err}`"
            );
        }

        // NoTokenPlanCredential：draw_image (DashScope) 与 voice_tts / voice_asr 拒 token-plan.*，文本槽放行
        let tp_url = "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1";
        assert!(
            validate_slot_admission(DrawImage, DashScope, tp_url, "wan2.7-image")
                .unwrap_err()
                .contains("Token Plan")
        );
        assert!(
            validate_slot_admission(
                DrawImage,
                DashScope,
                "https://token-plan.relay.example",
                "qwen-image-plus"
            )
            .unwrap_err()
            .contains("Token Plan")
        );
        assert!(
            validate_slot_admission(VoiceTts, DashScope, tp_url, "qwen3-tts-flash")
                .unwrap_err()
                .contains("Token Plan")
        );
        assert!(
            validate_slot_admission(
                VoiceTts,
                OpenAiCompat,
                "https://ark.cn-beijing.volces.com/api/coding/v3",
                "tts-1"
            )
            .unwrap_err()
            .contains("纯对话网关 该 Coding / Token Plan 专属端点")
        );
        assert!(validate_slot_admission(VoiceLlm, DashScope, tp_url, "qwen-plus").is_ok());
        assert!(validate_slot_admission(DrawText, DashScope, tp_url, "qwen-plus").is_ok());

        // 基础 URL 与模型 ID 安全边界（空串、明文非回环 HTTP、查询串、路径穿越、非法 Gemini 模型名）
        assert!(validate_slot_admission(VoiceLlm, OpenAiCompat, "", "gpt-4o").is_err());
        assert!(
            validate_slot_admission(VoiceLlm, OpenAiCompat, "http://api.openai.com/v1", "gpt-4o")
                .is_err()
        );
        assert!(
            validate_slot_admission(
                VoiceLlm,
                OpenAiCompat,
                "https://api.openai.com/v1?api-key=secret",
                "gpt-4o"
            )
            .is_err()
        );
        assert!(
            validate_slot_admission(
                VoiceLlm,
                OpenAiCompat,
                "https://api.openai.com/v1/../admin",
                "gpt-4o"
            )
            .is_err()
        );
        assert!(
            validate_slot_admission(
                DrawImage,
                GeminiNative,
                "https://generativelanguage.googleapis.com",
                "bad/model:inject"
            )
            .is_err()
        );
    }

    #[test]
    fn resolve_slot_effective_url_covers_all_eight_slots_c6_idempotency_and_scope_parity() {
        use crate::url::{compute_binding_scope, compute_effective_request_scope};
        use ModelSlotKind::{
            DrawImage, DrawText, LaserFeedback, VoiceAsr, VoiceJev, VoiceLlm, VoiceTts, VoiceVision,
        };
        use ProviderProtocolFamily::{
            DashScope, DoubaoWs, EdgeTts, GeminiNative, GptSovits, LocalGateway, OpenAiCompat,
            OpenRouter, TypeSafe,
        };

        // 穷举全部 8 个槽位 × 代表性允许协议的精确有效 URL（同时验证幂等性与 CredentialBindingScope 闭环）
        let cases: &[(ModelSlotKind, ProviderProtocolFamily, &str, &str, &str)] = &[
            // 1) VoiceLlm
            (
                VoiceLlm,
                OpenRouter,
                "https://openrouter.ai/api/v1",
                "openai/gpt-4o-mini",
                "https://openrouter.ai/api/v1/chat/completions",
            ),
            (
                VoiceLlm,
                DashScope,
                "https://dashscope.aliyuncs.com",
                "qwen-plus",
                "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
            ),
            (
                VoiceLlm,
                DashScope,
                "https://relay.example/tenant-a/api/v1",
                "qwen-plus",
                "https://relay.example/tenant-a/compatible-mode/v1/chat/completions",
            ),
            (
                VoiceLlm,
                OpenAiCompat,
                "https://api.openai.com/v1",
                "gpt-4o-mini",
                "https://api.openai.com/v1/chat/completions",
            ),
            (
                VoiceLlm,
                LocalGateway,
                "http://127.0.0.1:3425/v1",
                "qwen2.5:7b",
                "http://127.0.0.1:3425/v1/chat/completions",
            ),
            // 2) VoiceVision
            (
                VoiceVision,
                DashScope,
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "qwen3-omni-flash",
                "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
            ),
            (
                VoiceVision,
                OpenAiCompat,
                "https://api.openai.com/v1",
                "gpt-4o",
                "https://api.openai.com/v1/chat/completions",
            ),
            // 3) VoiceJev & 4) LaserFeedback
            (
                VoiceJev,
                TypeSafe,
                "https://api.typesafe.ai/v1",
                "jev-latest",
                "https://api.typesafe.ai/v1/systemone",
            ),
            (
                LaserFeedback,
                TypeSafe,
                "https://api.typesafe.ai",
                "jev-1.14",
                "https://api.typesafe.ai/v1/systemone",
            ),
            (
                VoiceJev,
                OpenRouter,
                "https://openrouter.ai/api/v1",
                "typesafe/jev-1.14",
                "https://openrouter.ai/api/alpha/decisions",
            ),
            (
                LaserFeedback,
                OpenRouter,
                "https://openrouter.ai",
                "typesafe/jev-1.13",
                "https://openrouter.ai/api/alpha/decisions",
            ),
            (
                VoiceJev,
                LocalGateway,
                "http://127.0.0.1:18090/v1",
                "onejev_1_6_4b",
                "http://127.0.0.1:18090/v1/systemone",
            ),
            (
                LaserFeedback,
                LocalGateway,
                "http://127.0.0.1:18088",
                "onejev-local",
                "http://127.0.0.1:18088/systemone",
            ),
            (
                VoiceJev,
                LocalGateway,
                "http://[::1]:18090/v1",
                "laya_multilingual",
                "http://[::1]:18090/v1/systemone",
            ),
            (
                LaserFeedback,
                LocalGateway,
                "http://127.0.0.1:3000/tenant/v1",
                "onejev_1_6_4b",
                "http://127.0.0.1:3000/tenant/v1/systemone",
            ),
            // 5) VoiceAsr
            (
                VoiceAsr,
                OpenAiCompat,
                "https://api.openai.com/v1",
                "whisper-1",
                "https://api.openai.com/v1/audio/transcriptions",
            ),
            (
                VoiceAsr,
                LocalGateway,
                "http://127.0.0.1:3425/v1",
                "whisper-large-v3",
                "http://127.0.0.1:3425/v1/audio/transcriptions",
            ),
            (
                VoiceAsr,
                DoubaoWs,
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
                "volc.bigasr.sauc.duration",
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            ),
            (
                VoiceAsr,
                DoubaoWs,
                "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
                "volc.bigasr.sauc.duration",
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            ),
            (
                VoiceAsr,
                DoubaoWs,
                "wss://openspeech.bytedance.com",
                "volc.bigasr.sauc.duration",
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            ),
            (
                VoiceAsr,
                DoubaoWs,
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel",
                "volc.bigasr.sauc.duration",
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel",
            ),
            (
                VoiceAsr,
                DoubaoWs,
                "wss://relay.example/tenant-a/api/v3/tts/bidirection",
                "volc.bigasr.sauc.duration",
                "wss://relay.example/tenant-a/api/v3/sauc/bigmodel_async",
            ),
            (
                VoiceAsr,
                DoubaoWs,
                "ws://127.0.0.1:9100/mock-asr",
                "volc.bigasr.sauc.duration",
                "ws://127.0.0.1:9100/mock-asr",
            ),
            // 6) VoiceTts（DashScope 多模态 vs SpeechSynthesizer + OpenAiCompat / LocalGateway + DoubaoWs / EdgeTts / GptSovits）
            (
                VoiceTts,
                DashScope,
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "qwen3-tts-flash",
                "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation",
            ),
            (
                VoiceTts,
                DashScope,
                "https://relay.example/tenant-a/compatible-mode/v1",
                "cosyvoice-v3.5-flash",
                "https://relay.example/tenant-a/api/v1/services/audio/tts/SpeechSynthesizer",
            ),
            (
                VoiceTts,
                OpenAiCompat,
                "https://api.openai.com/v1",
                "tts-1",
                "https://api.openai.com/v1/audio/speech",
            ),
            (
                VoiceTts,
                LocalGateway,
                "http://127.0.0.1:3425/v1",
                "kokoro-v1",
                "http://127.0.0.1:3425/v1/audio/speech",
            ),
            (
                VoiceTts,
                DoubaoWs,
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
                "seed-tts-2.0",
                "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
            ),
            (
                VoiceTts,
                DoubaoWs,
                "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
                "seed-tts-2.0",
                "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
            ),
            (
                VoiceTts,
                DoubaoWs,
                "wss://openspeech.bytedance.com",
                "seed-tts-2.0",
                "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
            ),
            (
                VoiceTts,
                DoubaoWs,
                "wss://relay.example/tenant-a/api/v3/sauc/bigmodel_async",
                "seed-tts-2.0",
                "wss://relay.example/tenant-a/api/v3/tts/bidirection",
            ),
            (
                VoiceTts,
                DoubaoWs,
                "ws://127.0.0.1:9100/mock-tts",
                "seed-tts-2.0",
                "ws://127.0.0.1:9100/mock-tts",
            ),
            (
                VoiceTts,
                EdgeTts,
                "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
                "edge-tts",
                "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            ),
            (
                VoiceTts,
                EdgeTts,
                "wss://speech.platform.bing.com",
                "edge-tts",
                "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            ),
            (
                VoiceTts,
                EdgeTts,
                "ws://127.0.0.1:9200/edge-mock",
                "edge-tts",
                "ws://127.0.0.1:9200/edge-mock",
            ),
            (
                VoiceTts,
                GptSovits,
                "http://127.0.0.1:9880",
                "gpt-sovits",
                "http://127.0.0.1:9880/tts",
            ),
            (
                VoiceTts,
                GptSovits,
                "http://127.0.0.1:9880/tts",
                "gpt-sovits",
                "http://127.0.0.1:9880/tts",
            ),
            (
                VoiceTts,
                GptSovits,
                "http://192.168.1.50:9880/proxy",
                "indextts",
                "http://192.168.1.50:9880/proxy/tts",
            ),
            (
                VoiceTts,
                GptSovits,
                "https://clone.example.com/tenant-a",
                "gpt-sovits",
                "https://clone.example.com/tenant-a/tts",
            ),
            // 7) DrawText
            (
                DrawText,
                OpenRouter,
                "https://openrouter.ai/api/v1",
                "openai/gpt-4o-mini",
                "https://openrouter.ai/api/v1/chat/completions",
            ),
            (
                DrawText,
                DashScope,
                "https://dashscope.aliyuncs.com",
                "qwen-plus",
                "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
            ),
            (
                DrawText,
                GeminiNative,
                "https://generativelanguage.googleapis.com",
                "gemini-2.5-flash",
                "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent",
            ),
            (
                DrawText,
                GeminiNative,
                "https://relay.example/gemini-proxy/v1beta",
                "models/gemini-2.5-flash",
                "https://relay.example/gemini-proxy/v1beta/models/gemini-2.5-flash:generateContent",
            ),
            (
                DrawText,
                OpenAiCompat,
                "https://api.openai.com/v1",
                "gpt-4o-mini",
                "https://api.openai.com/v1/chat/completions",
            ),
            (
                DrawText,
                LocalGateway,
                "http://127.0.0.1:3425/v1",
                "qwen2.5:7b",
                "http://127.0.0.1:3425/v1/chat/completions",
            ),
            // 8) DrawImage（保留基础端点供 draw_ai_cloud 按方言与生图/改图继续分派）
            (
                DrawImage,
                OpenRouter,
                "https://openrouter.ai/api/v1/",
                "openai/gpt-image-1",
                "https://openrouter.ai/api/v1",
            ),
            (
                DrawImage,
                DashScope,
                "https://relay.example/tenant-a/compatible-mode/v1",
                "wan2.7-image",
                "https://relay.example/tenant-a/api/v1",
            ),
            (
                DrawImage,
                GeminiNative,
                "https://generativelanguage.googleapis.com/v1beta",
                "gemini-2.5-flash-image",
                "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-image:generateContent",
            ),
            (
                DrawImage,
                OpenAiCompat,
                "https://api.openai.com/v1",
                "gpt-image-1",
                "https://api.openai.com/v1",
            ),
            (
                DrawImage,
                LocalGateway,
                "http://127.0.0.1:3425/v1",
                "flux-dev",
                "http://127.0.0.1:3425/v1",
            ),
        ];

        let mut covered_slots = HashSet::new();
        for &(slot, protocol, base_url, model_id, expected_url) in cases {
            covered_slots.insert(slot);
            let resolved = resolve_slot_effective_url(slot, protocol, base_url, model_id)
                .unwrap_or_else(|e| {
                    panic!("预期解析成功 ({slot:?}, {protocol:?}, {base_url}, {model_id}): {e}")
                });
            assert_eq!(
                resolved, expected_url,
                "resolve_slot_effective_url 偏离预期 ({slot:?}, {protocol:?}, {base_url})"
            );

            // 幂等性 / 尾缀门禁：LocalGateway 决策槽位禁止带 `/systemone` 操作后缀作为基础地址，其余槽位再次喂入结果须保持幂等
            if matches!((slot, protocol), (VoiceJev | LaserFeedback, LocalGateway)) {
                let err =
                    resolve_slot_effective_url(slot, protocol, &resolved, model_id).unwrap_err();
                assert_eq!(
                    err,
                    "本机网关决策槽位请填基础地址（如 http://127.0.0.1:3425/v1），不要包含操作后缀"
                );
            } else {
                let again = resolve_slot_effective_url(slot, protocol, &resolved, model_id)
                    .unwrap_or_else(|e| panic!("二次幂等解析失败 ({slot:?}, {protocol:?}): {e}"));
                assert_eq!(
                    again, resolved,
                    "resolve_slot_effective_url 非幂等 ({slot:?}, {protocol:?})"
                );
            }

            // 范围一致性（断言 A01）：从 base_url 派生的绑定范围必须与发网前重算的有效请求范围一致
            let binding_scope = compute_binding_scope(protocol, base_url).unwrap();
            let effective_scope = compute_effective_request_scope(protocol, &resolved).unwrap();
            assert_eq!(
                effective_scope, binding_scope,
                "有效请求 URL 范围漂移 ({slot:?}, {protocol:?}, {base_url} -> {resolved})"
            );
        }
        assert_eq!(covered_slots.len(), 8, "必须覆盖全部 8 个业务槽位");

        // I-1 / C6：LocalGateway 决策槽位拒绝以操作后缀结尾的基础地址（大小写不敏感、含尾 `/`），放行基础地址与非后缀租户路径
        for bad_base in [
            "http://127.0.0.1:18090/v1/systemone",
            "http://127.0.0.1:18090/v1/systemone/",
            "http://127.0.0.1:18090/v1/SYSTEMONE/",
            "http://127.0.0.1:3425/v1/decisions",
            "http://127.0.0.1:3425/v1/decisions/",
            "http://127.0.0.1:3425/v1/Decisions",
            "http://127.0.0.1:3425/v1/chat/completions",
            "http://127.0.0.1:3425/v1/models",
            "http://127.0.0.1:3425/v1/MODELS/",
            "http://127.0.0.1:3425/v1/images/generations",
            "http://127.0.0.1:3425/v1/images/edits",
            "http://127.0.0.1:3425/v1/audio/transcriptions",
            "http://127.0.0.1:3425/v1/audio/speech",
            "http://127.0.0.1:11434/api/show",
            "http://127.0.0.1:11434/api/tags",
        ] {
            for slot in [VoiceJev, LaserFeedback] {
                let err = validate_slot_admission(slot, LocalGateway, bad_base, "onejev_1_6_4b")
                    .unwrap_err();
                assert_eq!(
                    err,
                    "本机网关决策槽位请填基础地址（如 http://127.0.0.1:3425/v1），不要包含操作后缀",
                    "I-1 LocalGateway 操作后缀应被拒绝 ({slot:?}, {bad_base})"
                );
                assert!(
                    resolve_slot_effective_url(slot, LocalGateway, bad_base, "onejev_1_6_4b")
                        .is_err(),
                    "resolve_slot_effective_url 应同步拒绝 ({slot:?}, {bad_base})"
                );
            }
        }
        for (input, expected) in [
            (
                "http://127.0.0.1:3425/v1",
                "http://127.0.0.1:3425/v1/systemone",
            ),
            ("http://127.0.0.1:18090", "http://127.0.0.1:18090/systemone"),
            (
                "http://127.0.0.1:3425/tenant/models/v1",
                "http://127.0.0.1:3425/tenant/models/v1/systemone",
            ),
        ] {
            for slot in [VoiceJev, LaserFeedback] {
                let resolved =
                    resolve_slot_effective_url(slot, LocalGateway, input, "onejev_1_6_4b").unwrap();
                assert_eq!(
                    resolved, expected,
                    "LocalGateway 基础地址解析失配 ({slot:?}, {input})"
                );
                assert_eq!(
                    compute_effective_request_scope(LocalGateway, &resolved).unwrap(),
                    compute_binding_scope(LocalGateway, input).unwrap(),
                    "LocalGateway 有效地址与绑定范围必须一致 ({slot:?}, {input} -> {resolved})"
                );
            }
        }

        // 防绕过：任何被 validate_slot_admission 拒绝的输入在 resolve_slot_effective_url 同样必被拒
        assert!(
            resolve_slot_effective_url(
                VoiceJev,
                OpenAiCompat,
                "https://api.openai.com/v1",
                "typesafe/jev-1.14"
            )
            .is_err()
        );
        assert!(
            resolve_slot_effective_url(
                VoiceJev,
                OpenRouter,
                "https://relay.example.com/api/v1",
                "typesafe/jev-1.14"
            )
            .is_err()
        );
        assert!(
            resolve_slot_effective_url(
                VoiceTts,
                OpenRouter,
                "https://relay.example.com/api/v1",
                "tts-1"
            )
            .is_err()
        );
        assert!(
            resolve_slot_effective_url(
                VoiceAsr,
                DashScope,
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "qwen3-asr-flash"
            )
            .is_err()
        );
        assert!(
            resolve_slot_effective_url(
                VoiceAsr,
                EdgeTts,
                "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
                "edge-tts"
            )
            .is_err()
        );
        assert!(
            resolve_slot_effective_url(VoiceAsr, GptSovits, "http://127.0.0.1:9880", "gpt-sovits")
                .is_err()
        );
        assert!(
            resolve_slot_effective_url(
                VoiceLlm,
                DoubaoWs,
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
                "volc.bigasr.sauc.duration"
            )
            .is_err()
        );
    }

    #[test]
    fn local_jev_regions_base_url_passes_slot_admission_and_matches_catalog() {
        for vendor_id in ["local_onejev", "local_laya"] {
            let vendor = find_vendor(vendor_id).expect("本地 Jev 厂商必须存在");
            assert_eq!(vendor.regions.len(), 1);
            assert_eq!(vendor.regions[0].id, "loopback");
            assert_eq!(vendor.regions[0].endpoints.len(), 1);
            let base_url = vendor.regions[0].endpoints[0].base_url;
            assert_eq!(base_url, "http://127.0.0.1:18090/v1");

            let matched = match_vendor_by_url(base_url).expect("基础地址必须命中目录");
            assert_eq!((matched.0.id, matched.1.id), ("local_onejev", "loopback"));

            for slot in [ModelSlotKind::VoiceJev, ModelSlotKind::LaserFeedback] {
                assert!(
                    validate_slot_protocol(slot, ProviderProtocolFamily::LocalGateway, base_url)
                        .is_ok(),
                    "{vendor_id} base_url 应通过 {slot:?} 协议校验"
                );
                assert!(
                    validate_slot_admission(
                        slot,
                        ProviderProtocolFamily::LocalGateway,
                        base_url,
                        vendor.static_models[0].id
                    )
                    .is_ok(),
                    "{vendor_id} base_url 应通过 {slot:?} 准入校验"
                );
                assert_eq!(
                    resolve_slot_effective_url(
                        slot,
                        ProviderProtocolFamily::LocalGateway,
                        base_url,
                        vendor.static_models[0].id
                    )
                    .unwrap(),
                    "http://127.0.0.1:18090/v1/systemone"
                );
            }
        }
    }

    #[test]
    fn validate_slot_protocol_covers_104_cells_and_endpoint_policies_without_model_placeholder() {
        use ModelSlotKind::{
            DrawImage, DrawText, LaserFeedback, VoiceAsr, VoiceJev, VoiceLlm, VoiceTts, VoiceVision,
        };
        use ProviderProtocolFamily::{
            AssemblyAi, DashScope, Deepgram, DoubaoWs, EdgeTts, ElevenLabs, FishAudio,
            GeminiNative, GptSovits, LocalGateway, OpenAiCompat, OpenRouter, TypeSafe,
        };

        const ALL_SLOTS: [ModelSlotKind; 8] = [
            DrawImage,
            DrawText,
            LaserFeedback,
            VoiceLlm,
            VoiceVision,
            VoiceTts,
            VoiceAsr,
            VoiceJev,
        ];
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

        for protocol in ALL_PROTOCOLS {
            for slot in ALL_SLOTS {
                let res = validate_slot_protocol(slot, protocol, protocol.default_base_url());
                let should_allow = slot_spec(slot)
                    .accepted_legacy_protocols
                    .contains(&protocol);
                assert_eq!(
                    res.is_ok(),
                    should_allow,
                    "validate_slot_protocol 72 格失配 ({protocol:?} × {slot:?}): {res:?}"
                );
            }
        }

        // 不传模型名也能拦截非官方源站、LocalGateway 操作后缀、纯对话网关、百炼 ASR 与 Token Plan 主机
        assert!(
            validate_slot_protocol(VoiceJev, OpenRouter, "https://relay.example.com/api/v1")
                .unwrap_err()
                .contains("仅允许官方 https://openrouter.ai 源站")
        );
        assert!(
            validate_slot_protocol(LaserFeedback, TypeSafe, "https://relay.example.com/v1")
                .unwrap_err()
                .contains("仅允许官方 https://api.typesafe.ai 源站")
        );
        assert!(
            validate_slot_protocol(
                VoiceJev,
                LocalGateway,
                "http://127.0.0.1:18090/v1/systemone"
            )
            .unwrap_err()
            .contains("不要包含操作后缀")
        );
        assert!(
            validate_slot_protocol(VoiceJev, LocalGateway, "https://evil.example.com/v1")
                .unwrap_err()
                .contains("仅允许本机回环地址")
        );
        assert!(
            validate_slot_protocol(
                VoiceAsr,
                OpenAiCompat,
                "https://dashscope-intl.aliyuncs.com/compatible-mode/v1"
            )
            .unwrap_err()
            .contains("/audio/transcriptions")
        );
        assert!(
            validate_slot_protocol(VoiceTts, OpenAiCompat, "https://api.deepseek.com/v1")
                .unwrap_err()
                .contains("纯对话网关 DeepSeek 官方 API")
        );
        assert!(
            validate_slot_protocol(
                DrawImage,
                DashScope,
                "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1"
            )
            .unwrap_err()
            .contains("Token Plan")
        );
        assert!(validate_slot_protocol(DrawText, TypeSafe, "https://api.typesafe.ai/v1").is_err());
        assert!(validate_slot_protocol(DrawImage, OpenAiCompat, "").is_err());
    }

    #[test]
    fn validate_official_jev_model_helpers_trim_and_enforce_prefixes_and_bounds() {
        assert_eq!(
            validate_official_openrouter_jev_model("typesafe/jev-1.14"),
            Ok("typesafe/jev-1.14")
        );
        assert_eq!(
            validate_official_openrouter_jev_model("  typesafe/jev-1.13_beta-2  "),
            Ok("typesafe/jev-1.13_beta-2")
        );
        let max_or = format!("typesafe/jev-{}", "a".repeat(64 - "typesafe/jev-".len()));
        assert_eq!(max_or.len(), 64);
        assert_eq!(
            validate_official_openrouter_jev_model(&max_or),
            Ok(max_or.as_str())
        );
        let too_long_or = format!("{max_or}a");
        for bad in [
            "",
            "typesafe/jev-",
            "jev-latest",
            "google/gemini-2.5-flash",
            "typesafe/jev-1..2",
            "typesafe/jev-1/2",
            "typesafe/jev-1 2",
            too_long_or.as_str(),
        ] {
            assert!(
                validate_official_openrouter_jev_model(bad).is_err(),
                "OpenRouter 模型名应被拒绝: {bad:?}"
            );
        }

        assert_eq!(
            validate_official_typesafe_jev_model("jev-latest"),
            Ok("jev-latest")
        );
        assert_eq!(
            validate_official_typesafe_jev_model("  jev-1.14_rc.1  "),
            Ok("jev-1.14_rc.1")
        );
        let max_ts = format!("jev-{}", "b".repeat(64 - "jev-".len()));
        assert_eq!(max_ts.len(), 64);
        assert_eq!(
            validate_official_typesafe_jev_model(&max_ts),
            Ok(max_ts.as_str())
        );
        let too_long_ts = format!("{max_ts}b");
        for bad in [
            "",
            "jev-",
            "typesafe/jev-1.14",
            "gpt-4o",
            "jev-1..2",
            "jev-1/2",
            "jev-1:free",
            too_long_ts.as_str(),
        ] {
            assert!(
                validate_official_typesafe_jev_model(bad).is_err(),
                "TypeSafe 模型名应被拒绝: {bad:?}"
            );
        }
    }

    #[test]
    fn infer_vendor_and_region_covers_url_priority_all_nine_protocols_and_four_presets() {
        use LocalGatewayPreset::{CustomLoopback, Magpie, Ollama, OneApi};
        use ProviderProtocolFamily::{
            DashScope, DoubaoWs, EdgeTts, GeminiNative, GptSovits, LocalGateway, OpenAiCompat,
            OpenRouter, TypeSafe,
        };

        // 1) URL 优先识别：命中已知厂商源站时优先于 protocol / gateway_preset 回退
        let url_cases: &[(
            ProviderProtocolFamily,
            Option<LocalGatewayPreset>,
            &str,
            (&str, &str),
        )] = &[
            (
                OpenRouter,
                None,
                "https://openrouter.ai/api/v1",
                ("openrouter", "default"),
            ),
            (
                TypeSafe,
                None,
                "https://api.typesafe.ai/v1",
                ("typesafe", "default"),
            ),
            (
                OpenAiCompat,
                None,
                "https://api.openai.com/v1",
                ("openai", "default"),
            ),
            (
                OpenAiCompat,
                None,
                "https://api.siliconflow.cn/v1",
                ("siliconflow", "cn"),
            ),
            (
                DashScope,
                None,
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                ("dashscope", "cn_beijing"),
            ),
            (
                DashScope,
                None,
                "https://maas.qianwenaiapi.com/api/v1",
                ("dashscope", "cn_qianwen_maas"),
            ),
            (
                DashScope,
                None,
                "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
                ("dashscope", "intl_singapore"),
            ),
            (
                DashScope,
                None,
                "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
                ("dashscope", "token_plan"),
            ),
            (
                GeminiNative,
                None,
                "https://generativelanguage.googleapis.com",
                ("gemini", "default"),
            ),
            (
                LocalGateway,
                Some(Magpie),
                "http://127.0.0.1:3425/v1",
                ("magpie", "loopback"),
            ),
            (
                LocalGateway,
                Some(Ollama),
                "http://127.0.0.1:11434/v1",
                ("ollama", "loopback"),
            ),
            (
                LocalGateway,
                Some(OneApi),
                "http://127.0.0.1:3000/v1",
                ("one_api", "loopback"),
            ),
            (
                LocalGateway,
                Some(CustomLoopback),
                "http://127.0.0.1:8080/v1",
                ("custom_loopback", "loopback"),
            ),
            (
                LocalGateway,
                Some(CustomLoopback),
                "http://127.0.0.1:1234/v1",
                ("custom_loopback", "loopback"),
            ),
            // 协议相同、预设不同时仍以 URL 命中优先（ollama 与 magpie 同属 LocalGateway）
            (
                LocalGateway,
                Some(Magpie),
                "http://127.0.0.1:11434/v1",
                ("ollama", "loopback"),
            ),
            (
                DoubaoWs,
                None,
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
                ("doubao", "default"),
            ),
            (
                DoubaoWs,
                None,
                "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
                ("doubao", "default"),
            ),
            (
                DoubaoWs,
                None,
                "wss://openspeech.bytedance.com",
                ("doubao", "default"),
            ),
            (
                EdgeTts,
                None,
                "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
                ("edge_tts", "default"),
            ),
            (
                GptSovits,
                None,
                "http://127.0.0.1:9880",
                ("gpt_sovits", "loopback"),
            ),
            (
                GptSovits,
                None,
                "http://127.0.0.1:9880/tts",
                ("gpt_sovits", "loopback"),
            ),
            (
                GptSovits,
                None,
                "http://127.0.0.1:9881",
                ("gpt_sovits", "loopback"),
            ),
        ];

        for &(protocol, preset, url, (expected_vendor, expected_region)) in url_cases {
            let inferred = infer_vendor_and_region(protocol, preset, url);
            assert_eq!(
                inferred,
                (Some(expected_vendor), Some(expected_region)),
                "URL 优先推导失配: ({protocol:?}, {preset:?}, {url})"
            );
            assert!(
                validate_vendor_region_for_provider(inferred.0.unwrap(), inferred.1, protocol, url)
                    .is_ok(),
                "推导结果必须通过 validate_vendor_region_for_provider: {inferred:?}"
            );
        }

        // 2) 未命中同协议 URL 时按 6 协议 + 4 预设 + LocalGateway 无预设回退（region_id = None 保证自洽）
        let fallback_cases: &[(
            ProviderProtocolFamily,
            Option<LocalGatewayPreset>,
            &str,
            (Option<&str>, Option<&str>),
        )] = &[
            (
                OpenRouter,
                None,
                "https://relay.example.com/api/v1",
                (Some("openrouter"), None),
            ),
            (
                TypeSafe,
                None,
                "https://relay.example.com/v1",
                (Some("typesafe"), None),
            ),
            (
                GeminiNative,
                None,
                "https://relay.example.com/gemini-proxy/v1beta",
                (Some("gemini"), None),
            ),
            (
                DashScope,
                None,
                "https://relay.example.com/compatible-mode/v1",
                (Some("dashscope"), None),
            ),
            (
                OpenAiCompat,
                None,
                "https://relay.example.com/v1",
                (Some("custom_openai_compat"), None),
            ),
            (
                LocalGateway,
                Some(Magpie),
                "http://127.0.0.1:19425/v1",
                (Some("magpie"), None),
            ),
            (
                LocalGateway,
                Some(Ollama),
                "http://127.0.0.1:19434/v1",
                (Some("ollama"), None),
            ),
            (
                LocalGateway,
                Some(OneApi),
                "http://127.0.0.1:19300/v1",
                (Some("one_api"), None),
            ),
            (
                LocalGateway,
                Some(CustomLoopback),
                "http://127.0.0.1:19080/v1",
                (Some("custom_loopback"), None),
            ),
            (
                LocalGateway,
                None,
                "http://127.0.0.1:19080/v1",
                (Some("custom_loopback"), None),
            ),
            // 跨协议或内置非账本引擎 URL 绝不跨协议误认，按当前 (protocol, preset) 安全回退
            (
                OpenAiCompat,
                None,
                "https://openrouter.ai/api/v1",
                (Some("custom_openai_compat"), None),
            ),
            (
                OpenAiCompat,
                None,
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                (Some("custom_openai_compat"), None),
            ),
            (
                LocalGateway,
                Some(CustomLoopback),
                "http://127.0.0.1:18090/v1",
                (Some("custom_loopback"), None),
            ),
            (
                DoubaoWs,
                None,
                "wss://relay.example.com/tenant-a/api/v3/sauc/bigmodel_async",
                (Some("doubao"), None),
            ),
            (
                DoubaoWs,
                None,
                "ws://127.0.0.1:9100/mock",
                (Some("doubao"), None),
            ),
            (
                EdgeTts,
                None,
                "ws://127.0.0.1:9200/edge",
                (Some("edge_tts"), None),
            ),
            (
                GptSovits,
                None,
                "http://192.168.1.50:9880",
                (Some("gpt_sovits"), None),
            ),
            (
                GptSovits,
                None,
                "https://clone.example.com/tts",
                (Some("gpt_sovits"), None),
            ),
            (OpenAiCompat, None, "", (Some("custom_openai_compat"), None)),
        ];

        for &(protocol, preset, url, expected) in fallback_cases {
            let inferred = infer_vendor_and_region(protocol, preset, url);
            assert_eq!(
                inferred, expected,
                "回退推导失配: ({protocol:?}, {preset:?}, {url})"
            );
            assert!(
                validate_vendor_region_for_provider(inferred.0.unwrap(), inferred.1, protocol, url)
                    .is_ok(),
                "回退结果必须通过 validate_vendor_region_for_provider: {inferred:?}"
            );
        }
    }

    #[test]
    fn infer_vendor_and_region_always_passes_validate_vendor_region_for_provider_for_all_mix_combinations()
     {
        use LocalGatewayPreset::{CustomLoopback, Magpie, Ollama, OneApi};
        use ProviderProtocolFamily::{
            AssemblyAi, DashScope, Deepgram, DoubaoWs, EdgeTts, ElevenLabs, FishAudio,
            GeminiNative, GptSovits, LocalGateway, OpenAiCompat, OpenRouter, TypeSafe,
        };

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
        const ALL_PRESETS: [Option<LocalGatewayPreset>; 5] = [
            None,
            Some(Magpie),
            Some(Ollama),
            Some(OneApi),
            Some(CustomLoopback),
        ];

        // 覆盖全部目录端点、extra_allowed_origins、跨协议混搭、非标准本地端口、错路径官方域与非法地址
        let mut urls: Vec<&str> = Vec::new();
        for vendor in vendors() {
            for region in vendor.regions {
                for ep in region.endpoints {
                    urls.push(ep.base_url);
                }
                for &extra in region.extra_allowed_origins {
                    urls.push(extra);
                }
            }
        }
        urls.extend([
            "https://relay.example.com/v1",
            "https://relay.example.com/api/v1",
            "https://relay.example.com/compatible-mode/v1",
            "https://relay.example.com/gemini-proxy/v1beta",
            "http://127.0.0.1:18090/v1",
            "http://localhost:18090/v1",
            "http://[::1]:18090/v1",
            "http://127.0.0.1:19999/v1",
            "https://openrouter.ai/custom",
            "https://api.groq.com/v1",
            "https://open.bigmodel.cn/v1",
            "https://ark.cn-beijing.volces.com/api/v99",
            "http://openrouter.ai/api/v1",
            "https://user:pass@api.openai.com/v1",
            "https://api.openai.com/v1?api_key=secret",
            "https://api.openai.com/v1/../models",
            "",
            "   ",
        ]);

        // 穷举 6 协议 × 5 预设 × 全部 URL：每一组推导结果必须 100% 通过 validate_vendor_region_for_provider
        for protocol in ALL_PROTOCOLS {
            for preset in ALL_PRESETS {
                for &url in &urls {
                    let (vid, rid) = infer_vendor_and_region(protocol, preset, url);
                    let vid = vid.unwrap_or_else(|| {
                        panic!("infer_vendor_and_region 必须返回 vendor_id: ({protocol:?}, {preset:?}, {url:?})")
                    });
                    validate_vendor_region_for_provider(vid, rid, protocol, url).unwrap_or_else(
                        |err| {
                            panic!(
                                "自洽不变量被破坏: infer_vendor_and_region({protocol:?}, {preset:?}, {url:?}) => ({vid:?}, {rid:?}) 被 validate_vendor_region_for_provider 拒绝: {err}"
                            )
                        },
                    );
                }
            }
        }

        // 重点混搭组合精确断言（防回退到跨协议误认）
        let mix_cases: &[(
            ProviderProtocolFamily,
            Option<LocalGatewayPreset>,
            &str,
            (&str, Option<&str>),
        )] = &[
            (
                OpenAiCompat,
                None,
                "https://openrouter.ai/api/v1",
                ("custom_openai_compat", None),
            ),
            (
                OpenAiCompat,
                None,
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                ("custom_openai_compat", None),
            ),
            (
                OpenAiCompat,
                None,
                "https://maas.qianwenaiapi.com/compatible-mode/v1",
                ("custom_openai_compat", None),
            ),
            (
                OpenAiCompat,
                None,
                "https://api.typesafe.ai/v1",
                ("custom_openai_compat", None),
            ),
            (
                OpenAiCompat,
                None,
                "https://generativelanguage.googleapis.com",
                ("custom_openai_compat", None),
            ),
            (
                DashScope,
                None,
                "https://api.deepseek.com/v1",
                ("dashscope", None),
            ),
            (
                OpenRouter,
                None,
                "https://api.openai.com/v1",
                ("openrouter", None),
            ),
            (
                LocalGateway,
                Some(CustomLoopback),
                "http://127.0.0.1:18090/v1",
                ("custom_loopback", None),
            ),
            (
                LocalGateway,
                None,
                "http://127.0.0.1:18090/v1",
                ("custom_loopback", None),
            ),
            (
                LocalGateway,
                Some(Magpie),
                "http://127.0.0.1:18090/v1",
                ("magpie", None),
            ),
            (
                LocalGateway,
                Some(Ollama),
                "http://127.0.0.1:9880",
                ("ollama", None),
            ),
        ];
        for &(protocol, preset, url, (expected_vid, expected_rid)) in mix_cases {
            let inferred = infer_vendor_and_region(protocol, preset, url);
            assert_eq!(
                inferred,
                (Some(expected_vid), expected_rid),
                "混搭组合推导偏离预期: ({protocol:?}, {preset:?}, {url})"
            );
            assert!(
                validate_vendor_region_for_provider(expected_vid, expected_rid, protocol, url)
                    .is_ok()
            );
        }
    }

    #[test]
    fn magpie_sourced_vendors_and_siliconflow_intl_match_switch_and_validate() {
        use ProviderProtocolFamily::{DashScope, LocalGateway, OpenAiCompat, OpenRouter};

        // 1) 目录总数（28 厂商、35 区域）与零推广参数核验
        assert_eq!(vendors().len(), 28);
        let total_regions: usize = vendors().iter().map(|v| v.regions.len()).sum();
        assert_eq!(total_regions, 35);
        for vendor in vendors() {
            assert!(vendor.keys_url.is_none());
            for region in vendor.regions {
                for ep in region.endpoints {
                    assert!(
                        !ep.base_url.contains("aff=") && !ep.base_url.contains("utm_"),
                        "端点 URL 严禁包含推广参数: {}",
                        ep.base_url
                    );
                }
            }
        }

        // 2) 全部新增 7 家厂商 + 硅基流动双区元数据、match_vendor_by_url、infer 与 validate 校验
        let expected_regions: &[(&str, &[(&str, &str)], &[&str], &[WireKind])] = &[
            (
                "deepseek",
                &[("default", "https://api.deepseek.com/v1")],
                &[],
                &[WireKind::OpenAiChat],
            ),
            (
                "moonshot",
                &[
                    ("global", "https://api.moonshot.ai/v1"),
                    ("cn", "https://api.moonshot.cn/v1"),
                ],
                &[],
                &[WireKind::OpenAiChat],
            ),
            (
                "zhipu",
                &[
                    ("api", "https://open.bigmodel.cn/api/paas/v4"),
                    ("coding", "https://open.bigmodel.cn/api/coding/paas/v4"),
                ],
                &[],
                &[WireKind::OpenAiChat],
            ),
            (
                "minimax",
                &[
                    ("global", "https://api.minimax.io/v1"),
                    ("cn", "https://api.minimaxi.com/v1"),
                ],
                &[],
                &[WireKind::OpenAiChat],
            ),
            (
                "volcengine",
                &[
                    ("api", "https://ark.cn-beijing.volces.com/api/v3"),
                    ("coding", "https://ark.cn-beijing.volces.com/api/coding/v3"),
                    ("agent", "https://ark.cn-beijing.volces.com/api/plan/v3"),
                ],
                &[],
                &[WireKind::OpenAiChat],
            ),
            (
                "xai",
                &[("default", "https://api.x.ai/v1")],
                &["xai-"],
                &[WireKind::OpenAiChat],
            ),
            (
                "groq",
                &[("default", "https://api.groq.com/openai/v1")],
                &["gsk_"],
                &[WireKind::OpenAiChat, WireKind::OpenAiTranscribe],
            ),
            (
                "siliconflow",
                &[
                    ("cn", "https://api.siliconflow.cn/v1"),
                    ("intl", "https://api.siliconflow.com/v1"),
                ],
                &["sk-"],
                &[
                    WireKind::OpenAiChat,
                    WireKind::OpenAiImages,
                    WireKind::OpenAiSpeech,
                    WireKind::OpenAiTranscribe,
                ],
            ),
        ];

        for &(vendor_id, regions, expected_hints, expected_wires) in expected_regions {
            let vendor = find_vendor(vendor_id).unwrap_or_else(|| panic!("缺少厂商 {vendor_id}"));
            assert_eq!(vendor.legacy_protocol, Some(OpenAiCompat));
            assert_eq!(
                vendor.auth_scheme,
                Some(AuthHeaderScheme::AuthorizationBearer)
            );
            assert_eq!(vendor.key_shape, KeyShape::ApiKey);
            assert_eq!(vendor.key_prefix_hints, expected_hints);
            assert_eq!(vendor.discovery, ModelDiscoveryMode::OpenAiModels);
            assert!(!vendor.official_only);
            assert!(!vendor.is_local);
            assert_eq!(vendor.gateway_preset, None);
            assert_eq!(
                vendor.regions.len(),
                regions.len(),
                "厂商 {vendor_id} 区域数失配"
            );

            for (idx, &(region_id, base_url)) in regions.iter().enumerate() {
                let region = &vendor.regions[idx];
                assert_eq!(region.id, region_id);
                let wires: Vec<WireKind> = region.endpoints.iter().map(|ep| ep.wire).collect();
                assert_eq!(
                    wires, expected_wires,
                    "厂商 {vendor_id}/{region_id} 线型失配"
                );
                for ep in region.endpoints {
                    assert_eq!(ep.base_url, base_url);
                    assert_ne!(ep.wire, WireKind::DecideSystemOne);
                    assert_ne!(ep.wire, WireKind::DecideOpenRouter);
                }

                // 精确地址与 /chat/completions 子路径均可识别并切到目标区域
                let hit = match_vendor_by_url(base_url).map(|(v, r)| (v.id, r.id));
                assert_eq!(
                    hit,
                    Some((vendor_id, region_id)),
                    "精确匹配失配: {base_url}"
                );

                let chat_url = format!("{base_url}/chat/completions");
                let hit_chat = match_vendor_by_url(&chat_url).map(|(v, r)| (v.id, r.id));
                assert_eq!(
                    hit_chat,
                    Some((vendor_id, region_id)),
                    "子路径匹配失配: {chat_url}"
                );

                // 自动推导与校验闭环
                assert_eq!(
                    infer_vendor_and_region(OpenAiCompat, None, base_url),
                    (Some(vendor_id), Some(region_id))
                );
                assert!(
                    validate_vendor_region_for_provider(
                        vendor_id,
                        Some(region_id),
                        OpenAiCompat,
                        base_url
                    )
                    .is_ok()
                );

                // 跨协议绑定一律拒绝
                for wrong_proto in [DashScope, OpenRouter, LocalGateway] {
                    assert!(
                        validate_vendor_region_for_provider(
                            vendor_id,
                            Some(region_id),
                            wrong_proto,
                            base_url
                        )
                        .is_err(),
                        "{vendor_id}/{region_id} 必须拒绝错配协议 {wrong_proto:?}"
                    );
                }
            }
        }

        // 3) 区域切换与同源/跨源区域错配严格拦截（含智谱同源双路径与火山方舟同源三路径）
        let cross_region_mismatches: &[(&str, &str, &str)] = &[
            ("siliconflow", "cn", "https://api.siliconflow.com/v1"),
            ("siliconflow", "intl", "https://api.siliconflow.cn/v1"),
            ("moonshot", "global", "https://api.moonshot.cn/v1"),
            ("moonshot", "cn", "https://api.moonshot.ai/v1"),
            ("minimax", "global", "https://api.minimaxi.com/v1"),
            ("minimax", "cn", "https://api.minimax.io/v1"),
            (
                "zhipu",
                "api",
                "https://open.bigmodel.cn/api/coding/paas/v4",
            ),
            ("zhipu", "coding", "https://open.bigmodel.cn/api/paas/v4"),
            (
                "volcengine",
                "api",
                "https://ark.cn-beijing.volces.com/api/coding/v3",
            ),
            (
                "volcengine",
                "api",
                "https://ark.cn-beijing.volces.com/api/plan/v3",
            ),
            (
                "volcengine",
                "coding",
                "https://ark.cn-beijing.volces.com/api/v3",
            ),
            (
                "volcengine",
                "coding",
                "https://ark.cn-beijing.volces.com/api/plan/v3",
            ),
            (
                "volcengine",
                "agent",
                "https://ark.cn-beijing.volces.com/api/v3",
            ),
            (
                "volcengine",
                "agent",
                "https://ark.cn-beijing.volces.com/api/coding/v3",
            ),
            ("groq", "default", "https://api.groq.com/v1"),
            ("deepseek", "default", "https://api.openai.com/v1"),
            ("xai", "default", "https://api.deepseek.com/v1"),
        ];
        for &(vendor_id, region_id, mismatched_url) in cross_region_mismatches {
            assert!(
                validate_vendor_region_for_provider(
                    vendor_id,
                    Some(region_id),
                    OpenAiCompat,
                    mismatched_url
                )
                .is_err(),
                "跨区域或错路径必须被拒绝: ({vendor_id}, {region_id}, {mismatched_url})"
            );
        }

        // 4) 裸根域名、路径边界与未核实/不安全 URL 边界检查
        assert_eq!(
            match_vendor_by_url("https://open.bigmodel.cn").map(|(v, r)| (v.id, r.id)),
            Some(("zhipu", "api"))
        );
        assert_eq!(
            match_vendor_by_url("https://ark.cn-beijing.volces.com").map(|(v, r)| (v.id, r.id)),
            Some(("volcengine", "api"))
        );
        assert_eq!(
            match_vendor_by_url("https://API.GROQ.COM:443/openai/v1/audio/transcriptions")
                .map(|(v, r)| (v.id, r.id)),
            Some(("groq", "default"))
        );
        for non_matching in [
            "https://api.groq.com/v1",
            "https://ark.cn-beijing.volces.com/api/v30",
            "https://open.bigmodel.cn/api/paas/v40",
            "http://api.deepseek.com/v1",
            "https://api.x.ai:8443/v1",
            "https://api.siliconflow.com.evil.example/v1",
        ] {
            assert_eq!(
                match_vendor_by_url(non_matching),
                None,
                "非法或越界 URL 不应命中目录: {non_matching}"
            );
        }
    }

    #[test]
    fn validate_vendor_and_region_accepts_catalog_pairs_and_rejects_invalid() {
        for vendor in vendors() {
            assert!(
                validate_vendor_and_region(vendor.id, None).is_ok(),
                "目录内厂商 {} 省略 region_id 应通过",
                vendor.id
            );
            for region in vendor.regions {
                assert!(
                    validate_vendor_and_region(vendor.id, Some(region.id)).is_ok(),
                    "目录内 ({}, {}) 应通过",
                    vendor.id,
                    region.id
                );
            }
        }

        for (vendor_id, region_id) in [
            ("", None),
            ("   ", None),
            ("unknown_vendor", None),
            ("OpenRouter", None),
            (" openrouter ", None),
            ("openrouter", Some("")),
            ("openrouter", Some(" default ")),
            ("openrouter", Some("cn_beijing")),
            ("dashscope", Some("default")),
            ("dashscope", Some("us_west")),
            ("magpie", Some("default")),
            ("ollama", Some("default")),
            ("one_api", Some("default")),
            ("custom_loopback", Some("default")),
            ("custom_openai_compat", Some("default")),
            ("local_speech", Some("loopback")),
        ] {
            assert!(
                validate_vendor_and_region(vendor_id, region_id).is_err(),
                "非法组合 ({vendor_id:?}, {region_id:?}) 必须被拒绝"
            );
        }
    }

    #[test]
    fn validate_vendor_region_for_provider_enforces_protocol_and_region_origin_parity() {
        use ProviderProtocolFamily::{
            DashScope, DoubaoWs, EdgeTts, GeminiNative, GptSovits, LocalGateway, OpenAiCompat,
            OpenRouter, TypeSafe,
        };

        // 1) 目录内所有带 legacy_protocol 的厂商 × 区域 × 全部端点与 extra_allowed_origins 均应通过
        for vendor in vendors() {
            let Some(protocol) = vendor.legacy_protocol else {
                continue;
            };
            for region in vendor.regions {
                for ep in region.endpoints {
                    assert!(
                        validate_vendor_region_for_provider(
                            vendor.id,
                            Some(region.id),
                            protocol,
                            ep.base_url
                        )
                        .is_ok(),
                        "目录合法组合应通过: ({}, {}, {:?}, {})",
                        vendor.id,
                        region.id,
                        protocol,
                        ep.base_url
                    );
                }
                for &extra in region.extra_allowed_origins {
                    assert!(
                        validate_vendor_region_for_provider(
                            vendor.id,
                            Some(region.id),
                            protocol,
                            extra
                        )
                        .is_ok(),
                        "extra_allowed_origins 合法组合应通过: ({}, {}, {:?}, {})",
                        vendor.id,
                        region.id,
                        protocol,
                        extra
                    );
                }
            }
        }

        // 2) 合法边界：大小写/默认端口归一化、本机回环别名、无区域自定义中转
        for (vendor_id, region_id, protocol, url) in [
            (
                "openai",
                Some("default"),
                OpenAiCompat,
                "https://API.OPENAI.COM:443/v1",
            ),
            (
                "dashscope",
                Some("intl_singapore"),
                DashScope,
                "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
            ),
            (
                "magpie",
                Some("loopback"),
                LocalGateway,
                "http://localhost:3425/v1",
            ),
            (
                "ollama",
                Some("loopback"),
                LocalGateway,
                "http://[::1]:11434/v1",
            ),
            (
                "custom_loopback",
                Some("loopback"),
                LocalGateway,
                "http://127.0.0.1:1234/v1",
            ),
            (
                "custom_openai_compat",
                None,
                OpenAiCompat,
                "https://relay.example.com/v1",
            ),
            (
                "dashscope",
                None,
                DashScope,
                "https://relay.example.com/compatible-mode/v1",
            ),
            ("magpie", None, LocalGateway, "http://127.0.0.1:19425/v1"),
            (
                "doubao",
                Some("default"),
                DoubaoWs,
                "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
            ),
            (
                "doubao",
                Some("default"),
                DoubaoWs,
                "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
            ),
            (
                "doubao",
                Some("default"),
                DoubaoWs,
                "wss://openspeech.bytedance.com",
            ),
            (
                "doubao",
                None,
                DoubaoWs,
                "wss://relay.example.com/api/v3/sauc/bigmodel_async",
            ),
            (
                "edge_tts",
                Some("default"),
                EdgeTts,
                "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            ),
            ("edge_tts", None, EdgeTts, "ws://127.0.0.1:9200/edge"),
            (
                "gpt_sovits",
                Some("loopback"),
                GptSovits,
                "http://127.0.0.1:9880/tts",
            ),
            (
                "gpt_sovits",
                Some("loopback"),
                GptSovits,
                "http://127.0.0.1:9881",
            ),
            (
                "gpt_sovits",
                None,
                GptSovits,
                "http://192.168.1.50:9880/tts",
            ),
        ] {
            assert!(
                validate_vendor_region_for_provider(vendor_id, region_id, protocol, url).is_ok(),
                "预期合法: ({vendor_id}, {region_id:?}, {protocol:?}, {url})"
            );
        }

        // 3) 协议错配（含无 legacy_protocol 的内置本地引擎/WebSocket 语音厂商）一律拒绝
        for (vendor_id, region_id, protocol, url) in [
            (
                "local_onejev",
                Some("loopback"),
                OpenRouter,
                "http://127.0.0.1:18090/v1",
            ),
            (
                "local_onejev",
                Some("loopback"),
                LocalGateway,
                "http://127.0.0.1:18090/v1",
            ),
            (
                "local_laya",
                None,
                LocalGateway,
                "http://127.0.0.1:18090/v1",
            ),
            (
                "doubao",
                Some("default"),
                OpenAiCompat,
                "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
            ),
            (
                "doubao",
                Some("default"),
                EdgeTts,
                "wss://openspeech.bytedance.com/api/v3/tts/bidirection",
            ),
            (
                "edge_tts",
                None,
                OpenAiCompat,
                "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            ),
            (
                "gpt_sovits",
                Some("loopback"),
                LocalGateway,
                "http://127.0.0.1:9880",
            ),
            (
                "openai",
                Some("default"),
                DashScope,
                "https://api.openai.com/v1",
            ),
            (
                "openrouter",
                Some("default"),
                OpenAiCompat,
                "https://openrouter.ai/api/v1",
            ),
            (
                "dashscope",
                Some("cn_beijing"),
                OpenAiCompat,
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
            ),
            (
                "gemini",
                Some("default"),
                OpenAiCompat,
                "https://generativelanguage.googleapis.com",
            ),
            (
                "magpie",
                Some("loopback"),
                OpenAiCompat,
                "http://127.0.0.1:3425/v1",
            ),
            (
                "custom_openai_compat",
                None,
                DashScope,
                "https://relay.example.com/v1",
            ),
        ] {
            let err = validate_vendor_region_for_provider(vendor_id, region_id, protocol, url)
                .unwrap_err();
            assert!(
                err.contains("协议"),
                "协议错配应给出协议相关提示 ({vendor_id}, {protocol:?}): {err}"
            );
        }

        // 4) 区域源站错配（如 openai/default 配 relay.example.com、跨区、降级、错端口、伪域名与无区域厂商带 region_id）一律拒绝
        for (vendor_id, region_id, protocol, url) in [
            (
                "openai",
                Some("default"),
                OpenAiCompat,
                "https://relay.example.com/v1",
            ),
            (
                "openai",
                Some("default"),
                OpenAiCompat,
                "http://api.openai.com/v1",
            ),
            (
                "openai",
                Some("default"),
                OpenAiCompat,
                "https://api.openai.com:8443/v1",
            ),
            (
                "openai",
                Some("default"),
                OpenAiCompat,
                "https://api.openai.com.evil.example/v1",
            ),
            (
                "dashscope",
                Some("cn_beijing"),
                DashScope,
                "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            ),
            (
                "dashscope",
                Some("intl_singapore"),
                DashScope,
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
            ),
            (
                "dashscope",
                Some("cn_beijing"),
                DashScope,
                "https://relay.example.com/compatible-mode/v1",
            ),
            (
                "openrouter",
                Some("default"),
                OpenRouter,
                "https://relay.example.com/api/v1",
            ),
            (
                "typesafe",
                Some("default"),
                TypeSafe,
                "https://relay.example.com/v1",
            ),
            (
                "gemini",
                Some("default"),
                GeminiNative,
                "https://relay.example.com/v1beta",
            ),
            (
                "siliconflow",
                Some("cn"),
                OpenAiCompat,
                "https://api.openai.com/v1",
            ),
            (
                "magpie",
                Some("loopback"),
                LocalGateway,
                "http://127.0.0.1:11434/v1",
            ),
            (
                "ollama",
                Some("loopback"),
                LocalGateway,
                "http://127.0.0.1:3425/v1",
            ),
            (
                "custom_loopback",
                Some("loopback"),
                LocalGateway,
                "http://127.0.0.1:9999/v1",
            ),
            (
                "custom_openai_compat",
                Some("default"),
                OpenAiCompat,
                "https://relay.example.com/v1",
            ),
            ("openai", Some("default"), OpenAiCompat, ""),
            (
                "openai",
                Some("default"),
                OpenAiCompat,
                "https://user:pass@api.openai.com/v1",
            ),
            (
                "openai",
                Some("default"),
                OpenAiCompat,
                "https://api.openai.com/v1?api_key=secret",
            ),
            (
                "openai",
                Some("default"),
                OpenAiCompat,
                "https://api.openai.com/v1/../models",
            ),
            (
                "doubao",
                Some("default"),
                DoubaoWs,
                "wss://relay.example.com/api/v3/sauc/bigmodel_async",
            ),
            (
                "edge_tts",
                Some("default"),
                EdgeTts,
                "ws://127.0.0.1:9200/edge",
            ),
            (
                "gpt_sovits",
                Some("loopback"),
                GptSovits,
                "http://192.168.1.50:9880",
            ),
        ] {
            assert!(
                validate_vendor_region_for_provider(vendor_id, region_id, protocol, url).is_err(),
                "区域源站错配或非法地址必须被拒绝: ({vendor_id}, {region_id:?}, {protocol:?}, {url})"
            );
        }
    }
}
