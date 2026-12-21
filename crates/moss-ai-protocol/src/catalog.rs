//! 纯数据 AI 供应商、协议线型与用途槽位唯一真源目录（Rank 0，零网络、零 I/O、零工作区依赖）。
//!
//! 设计原则（参考 `yetone/magpie` MIT 的“厂商纯数据表 × 封闭协议线型集合”拆分，严格守住 MOSS 安全红线）：
//! - **厂商与协议解耦**：每个厂商声明自身支持的封闭 `WireKind` 端点、区域、鉴权方案、密钥形态与模型发现模式；
//! - **零盲探、零双头喷密钥、零 URL 传 Key**：所有查询助手均为纯内存离线函数，绝不联网、绝不记录/回显 `raw_key`；
//! - **100% 源自仓库真值（基线 `548535a2`）**：不编造仓库里不存在的域名或控制台链接；
//!   不同历史文件间尚存的默认地址或准入漂移（待第 3 批收敛）在对应条目旁如实注明：
//!   1. DashScope 默认基础地址三处不一致：`registry.rs:64` 为 `https://dashscope.aliyuncs.com/compatible-mode/v1`，
//!      `frontend/src/aiProviders.js:28` / `laser-contracts/src/draw_ai.rs:162` 为裸域 `https://dashscope.aliyuncs.com`，
//!      `url.rs:13` / `moss-voice/src/models/presets.rs:23` / `frontend/src/voiceState/sections.js:88` 为 `https://maas.qianwenaiapi.com/api/v1`；
//!      本目录已按真实区域（`cn_beijing` / `cn_qianwen_maas` / `intl_singapore` / `token_plan`）如实收录；
//!   2. `LocalGateway` 总默认地址两处不一致：`registry.rs:66` 为 `http://127.0.0.1:3425/v1`（Magpie），
//!      `frontend/src/aiProviders.js:44` 为 `http://127.0.0.1:11434/v1`（Ollama）；
//!   3. `LocalGatewayPreset::CustomLoopback` 默认地址两处不一致：`registry.rs:90` 为 `http://127.0.0.1:8080/v1`，
//!      `frontend/src/aiProviders.js:82` 为 `http://127.0.0.1:1234/v1`；
//!   4. `voice_jev` 协议准入漂移：`docs/developer/safety.md:197`、`docs/developer/api-contracts.md:407` 与
//!      `frontend/src/aiProviders.js:226-227` 将 `voice_jev` 限定为 `[openrouter, typesafe, local_gateway]`，
//!      而 `storage.rs:1112-1135` 与 `registry_bridge.rs:280` 尚未收口 `openai_compat`/`dashscope`；
//!      本目录按安全与前端契约收口为 `[openrouter, typesafe, local_gateway]`，待第 3 批同步收口 `storage.rs`。

use crate::registry::{AuthHeaderScheme, LocalGatewayPreset, ProviderProtocolFamily};
use crate::ssrf::is_loopback_host;
use crate::url::raw_path_has_traversal;
use serde::{Deserialize, Serialize};
use url::Url;

/// 目录快照结构版本。
pub const CATALOG_VERSION: u32 = 1;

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
    #[serde(rename = "doubao_openspeech_ws")]
    DoubaoOpenSpeechWs,
    #[serde(rename = "edge_tts")]
    EdgeTts,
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
            Self::DoubaoOpenSpeechWs => "doubao_openspeech_ws",
            Self::EdgeTts => "edge_tts",
            Self::LocalEngine => "local_engine",
            Self::DecideOpenRouter => "decide_openrouter",
            Self::DecideSystemOne => "decide_systemone",
        }
    }

    pub const fn is_websocket(self) -> bool {
        matches!(self, Self::DoubaoOpenSpeechWs | Self::EdgeTts)
    }
}

/// 全部协议线型清单（固定顺序）。
pub const ALL_WIRES: &[WireKind] = &[
    WireKind::OpenAiChat,
    WireKind::OpenAiImages,
    WireKind::GeminiGenerate,
    WireKind::DashScopeAsyncImage,
    WireKind::OpenAiSpeech,
    WireKind::OpenAiTranscribe,
    WireKind::DashScopeTts,
    WireKind::DashScopeAsr,
    WireKind::DoubaoOpenSpeechWs,
    WireKind::EdgeTts,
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
    /// 密钥管理页面链接；基线 `548535a2` 源码未收录任何外部控制台链接，当前一律为 `None`（不虚构域名）。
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

// ── 静态厂商表（全部来自基线 548535a2 仓库真实源码） ─────────────────────────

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

const TYPESAFE_STATIC_MODELS: &[StaticModelSpec] = &[StaticModelSpec {
    id: "jev-latest",
    label: "TypeSafe Jev（仅决策槽位）",
    capabilities: &[],
}];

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
            wire: WireKind::DoubaoOpenSpeechWs,
            base_url: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
        },
        VendorEndpoint {
            wire: WireKind::DoubaoOpenSpeechWs,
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

// `crates/moss-ai-protocol/src/dialect.rs:47`、`capability.rs:670` 与 `frontend/src/voiceState/sections.js:1253-1288`。
const SILICONFLOW_REGIONS: &[VendorRegion] = &[VendorRegion {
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
}];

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

const LOCAL_JEV_REGIONS: &[VendorRegion] = &[VendorRegion {
    id: "loopback",
    label: "本机决策网关（127.0.0.1:18090）",
    endpoints: &[VendorEndpoint {
        wire: WireKind::DecideSystemOne,
        base_url: "http://127.0.0.1:18090/v1/systemone",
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

/// 全部已登记 AI 厂商与内置本地引擎目录（17 项，顺序稳定）。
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
        discovery: ModelDiscoveryMode::StaticList,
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
        legacy_protocol: None,
        keys_url: None,
        auth_scheme: None,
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
        legacy_protocol: None,
        keys_url: None,
        auth_scheme: None,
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
        legacy_protocol: None,
        keys_url: None,
        auth_scheme: None,
        key_shape: KeyShape::None,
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

/// 全部 8 个正交业务用途槽位（顺序与 `ModelSlotKind`、`ALL_SLOT_KINDS`、`AI_SLOT_DEFS` 严格一致）。
pub const SLOTS: &[SlotSpec] = &[
    SlotSpec {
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
        policies: &[SlotPolicy::NoFallback],
    },
    SlotSpec {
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
    },
    SlotSpec {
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
    },
    SlotSpec {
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
    },
    SlotSpec {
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
    },
    SlotSpec {
        id: "voice_tts",
        label: "语音合成 TTS",
        accepted_wires: &[
            WireKind::OpenAiSpeech,
            WireKind::DashScopeTts,
            WireKind::DoubaoOpenSpeechWs,
            WireKind::EdgeTts,
            WireKind::LocalEngine,
        ],
        accepted_legacy_protocols: &[
            ProviderProtocolFamily::DashScope,
            ProviderProtocolFamily::OpenAiCompat,
            ProviderProtocolFamily::LocalGateway,
        ],
        policies: &[SlotPolicy::NoChatOnlyGateway, SlotPolicy::NoFallback],
    },
    SlotSpec {
        id: "voice_asr",
        label: "语音识别 ASR",
        accepted_wires: &[
            WireKind::OpenAiTranscribe,
            WireKind::DashScopeAsr,
            WireKind::DoubaoOpenSpeechWs,
            WireKind::LocalEngine,
        ],
        // 按 `n240` (`url.rs:446` + `storage.rs:1137`)，`voice_asr` 拒绝 `DashScope`（无 `/audio/transcriptions`）。
        accepted_legacy_protocols: &[
            ProviderProtocolFamily::OpenAiCompat,
            ProviderProtocolFamily::LocalGateway,
        ],
        policies: &[SlotPolicy::NoChatOnlyGateway, SlotPolicy::NoFallback],
    },
    SlotSpec {
        id: "voice_jev",
        label: "语音前置筛选",
        accepted_wires: &[
            WireKind::DecideOpenRouter,
            WireKind::DecideSystemOne,
            WireKind::LocalEngine,
        ],
        // 对齐 `safety.md:197`、`api-contracts.md:407` 与 `frontend/src/aiProviders.js:226-227`；
        // `storage.rs:1112-1135` 尚未收口 `openai_compat`/`dashscope`，待第 3 批收敛。
        accepted_legacy_protocols: &[
            ProviderProtocolFamily::OpenRouter,
            ProviderProtocolFamily::TypeSafe,
            ProviderProtocolFamily::LocalGateway,
        ],
        policies: &[SlotPolicy::NoFallback],
    },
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

fn has_forbidden_secret_query(parsed: &Url) -> bool {
    const SECRET_KEYS: &[&str] = &[
        "key",
        "api_key",
        "apikey",
        "token",
        "access_token",
        "auth",
        "secret",
        "password",
        "x-goog-api-key",
        "x-api-key",
    ];
    parsed.query_pairs().any(|(k, _)| {
        let lower = k.to_ascii_lowercase();
        SECRET_KEYS.contains(&lower.as_str())
    })
}

/// 纯离线按源站（协议 + 主机 + 有效端口）与路径前缀匹配目录中的 `(厂商, 区域)`。
///
/// 安全拦截：拒绝空白、占位符 `<`/`>`、账号密码 `userinfo`、`#` 片段、反斜杠或 `.`/`..` 路径穿越、
/// 携带敏感查询参数（如 `?key=...`）以及协议/端口失配的输入。
pub fn match_vendor_by_url(raw_url: &str) -> Option<(&'static VendorSpec, &'static VendorRegion)> {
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
        assert_eq!(wires().len(), 13);
    }

    #[test]
    fn all_catalog_urls_follow_tls_and_loopback_rules() {
        for vendor in vendors() {
            assert!(
                vendor.keys_url.is_none(),
                "基线 548535a2 未核实外部控制台链接，禁止虚构 keys_url: {}",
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
            DashScope, GeminiNative, LocalGateway, OpenAiCompat, OpenRouter, TypeSafe,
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
                &[DashScope, OpenAiCompat, LocalGateway],
                false,
            ),
            (
                "voice_asr",
                ModelSlotKind::VoiceAsr,
                &[OpenAiCompat, LocalGateway],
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

        // TypeSafe 严格仅限 laser_feedback 与 voice_jev
        for slot in slots() {
            let allows_typesafe = slot
                .accepted_legacy_protocols
                .contains(&ProviderProtocolFamily::TypeSafe);
            assert_eq!(
                allows_typesafe,
                matches!(slot.id, "laser_feedback" | "voice_jev"),
                "TypeSafe 仅允许绑定到决策槽位，误放行槽位: {}",
                slot.id
            );
        }

        // voice_asr 排除 DashScope（n240）
        let asr = find_slot("voice_asr").unwrap();
        assert!(!asr.accepted_legacy_protocols.contains(&DashScope));
        assert!(asr.policies.contains(&SlotPolicy::NoChatOnlyGateway));
        assert!(
            find_slot("voice_tts")
                .unwrap()
                .policies
                .contains(&SlotPolicy::NoChatOnlyGateway)
        );
        assert!(
            find_slot("laser_feedback")
                .unwrap()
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
        assert_eq!(snapshot.vendors.len(), 17);
        assert_eq!(snapshot.slots.len(), 8);
        assert_eq!(snapshot.wires.len(), 13);

        let value =
            serde_json::to_value(snapshot).expect("CatalogSnapshot 必须能完整序列化为 JSON");
        assert_eq!(value["version"], 1);
        assert_eq!(value["vendors"].as_array().map(Vec::len), Some(17));
        assert_eq!(value["slots"].as_array().map(Vec::len), Some(8));
        assert_eq!(value["wires"].as_array().map(Vec::len), Some(13));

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
                "doubao_openspeech_ws",
                "edge_tts",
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
                SlotPolicy::NoFallback,
                SlotPolicy::SupportsSingleLayerFallback,
            ])
            .unwrap(),
            serde_json::json!([
                "official_or_loopback_only",
                "no_chat_only_gateway",
                "no_fallback",
                "supports_single_layer_fallback"
            ])
        );

        // 核验核心厂商查找与关键安全属性
        let ts = find_vendor("typesafe").unwrap();
        assert!(ts.official_only);
        assert_eq!(ts.legacy_protocol, Some(ProviderProtocolFamily::TypeSafe));
        assert_eq!(ts.discovery, ModelDiscoveryMode::StaticList);

        let gemini = find_vendor("gemini").unwrap();
        assert_eq!(gemini.auth_scheme, Some(AuthHeaderScheme::XGoogApiKey));

        let doubao = find_vendor("doubao").unwrap();
        assert_eq!(doubao.key_shape, KeyShape::AppIdAndToken);
        assert_eq!(doubao.legacy_protocol, None);

        let speech = find_vendor("local_speech").unwrap();
        assert!(speech.is_local);
        assert!(speech.regions.is_empty());
        assert!(!speech.static_models.is_empty());

        assert_eq!(find_vendor("nonexistent"), None);
        assert_eq!(find_slot("nonexistent"), None);
    }
}
