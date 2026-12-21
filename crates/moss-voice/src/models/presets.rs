/// 自建声音克隆服务默认地址与可选引擎标识（GPT-SoVITS `api_v2.py` / IndexTTS 流式兼容服务）。
pub const GPT_SOVITS_DEFAULT_URL: &str = "http://127.0.0.1:9880";
pub const GPT_SOVITS_TTS_URL: &str = "http://127.0.0.1:9880/tts";
pub const GPT_SOVITS_DEFAULT_MODEL: &str = "gpt-sovits";
pub const GPT_SOVITS_MODELS: [&str; 2] = [GPT_SOVITS_DEFAULT_MODEL, "indextts"];

/// 微软 Edge 在线朗读免费语音合成默认地址、模型标识与常用中文音色（n167，非官方接口，免密钥）。
pub const EDGE_TTS_URL: &str =
    "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1";
pub const EDGE_TTS_MODEL: &str = "edge-tts";
pub const EDGE_TTS_DEFAULT_VOICE: &str = "zh-CN-XiaoxiaoNeural";
pub const EDGE_TTS_VOICES: [&str; 6] = [
    EDGE_TTS_DEFAULT_VOICE,
    "zh-CN-YunxiNeural",
    "zh-CN-XiaoyiNeural",
    "zh-CN-YunjianNeural",
    "zh-CN-XiaohanNeural",
    "zh-CN-YunyangNeural",
];

/// 千问 AI / 阿里云百炼原生语音合成与声音复刻默认地址和模型（n123）。
pub const DASHSCOPE_API_BASE_URL: &str = "https://maas.qianwenaiapi.com/api/v1";
pub const DASHSCOPE_TTS_URL: &str =
    "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/SpeechSynthesizer";
pub const DASHSCOPE_CUSTOMIZATION_URL: &str =
    "https://maas.qianwenaiapi.com/api/v1/services/audio/tts/customization";
pub const DASHSCOPE_TTS_MODEL: &str = "qwen-audio-3.1-tts-flash";
pub const DASHSCOPE_TTS_MODELS: [&str; 7] = [
    DASHSCOPE_TTS_MODEL,
    "qwen-audio-3.1-tts-plus",
    "qwen-audio-3.0-tts-flash",
    "qwen-audio-3.0-tts-plus",
    "cosyvoice-v3.5-flash",
    "cosyvoice-v3.5-plus",
    "qwen3-tts-flash",
];

/// 豆包流式识别默认地址与资源 ID（与 `moss-voice-providers::doubao` 的默认值一致，桌面端测试核对）。
pub const DOUBAO_ASR_URL: &str = "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async";
pub const DOUBAO_ASR_RESOURCE: &str = "volc.bigasr.sauc.duration";
pub const DOUBAO_ASR_RESOURCES: [&str; 4] = [
    DOUBAO_ASR_RESOURCE,
    "volc.bigasr.sauc.concurrent",
    "volc.seedasr.sauc.duration",
    "volc.seedasr.sauc.concurrent",
];
/// 豆包双向流式合成默认地址与资源 ID。
pub const DOUBAO_TTS_URL: &str = "wss://openspeech.bytedance.com/api/v3/tts/bidirection";
pub const DOUBAO_TTS_RESOURCE: &str = "seed-tts-2.0";
pub const DOUBAO_TTS_RESOURCES: [&str; 3] = [
    DOUBAO_TTS_RESOURCE,
    "seed-tts-1.0",
    "volc.service_type.10029",
];
/// Cline API（`api.cline.bot`）的 ClinePass 包月订阅模型 ID：`/models` 不动态返回 `cline-pass/` 前缀，
/// 读取大模型列表时置顶补齐，避免订阅用户误选按量计费模型触发 HTTP 402。
pub const CLINE_PASS_MODELS: [&str; 17] = [
    "cline-pass/deepseek-v4.1-flash",
    "cline-pass/deepseek-v4.1-flash-1017",
    "cline-pass/deepseek-v4-pro",
    "cline-pass/kimi-k3",
    "cline-pass/kimi-k3.1-pro",
    "cline-pass/glm-5.3",
    "cline-pass/glm-5.3-flash",
    "cline-pass/minimax-m3",
    "cline-pass/minimax-m3.1-flash",
    "cline-pass/mimo-v2.6-pro",
    "cline-pass/mimo-v2.6-flash",
    "cline-pass/mimo-v2.5-pro",
    "cline-pass/mimo-v2.5",
    "cline-pass/qwen3.8-max",
    "cline-pass/qwen3.7-max",
    "cline-pass/qwen3.7-plus",
    "cline-pass/muse-spark-1.3-contributor",
];

/// Cline 免费模型 ID（对齐 `yetone/magpie` `internal/provider/cline.go` 的 `clineFree`）：
/// 在 Cline 官方客户端通过 `recommended-models` 下发，独立于 ClinePass 配额。
pub const CLINE_FREE_MODELS: [&str; 4] = [
    "cline-free/deepseek-v4.1-flash",
    "cline-free/mimo-v2.6-flash",
    "cline-free/muse-spark-1.3-contributor",
    "stealth/space-bunny-alpha",
];

/// 阿里云百炼 / 千问开放平台按量付费常用大模型预设（对齐前端 `QWEN_MAAS_PRESET_MODELS`，含小智测速报告参考模型）：
/// 读取大模型列表时置顶常用型号与快照模型，不改默认模型。
pub const DASHSCOPE_LLM_PRESET_MODELS: [&str; 13] = [
    "qwen3.8-flash",
    "qwen3.8-max",
    "qwen3.7-plus",
    "qwen3.7-max",
    "qwen3.6-flash",
    "qwen3-8b",
    "qwen-flash-2025-07-28",
    "qwen4-max",
    "qwen3-max",
    "qwen-plus",
    "qwen-turbo",
    "qwen-max",
    "qwen3-coder-plus",
];

/// 千问开放平台 / 阿里云百炼 / Qwen Cloud 的 Token Plan 套餐可用模型（对齐 `yetone/magpie` `alibabaPlanModels`）：
/// 套餐端点（`token-plan.maas.qianwenaiapi.com`、`token-plan.*.maas.aliyuncs.com`、`token-plan.maas.qwencloudapi.com`）
/// 的 `/models` 可能返回 404 或不完整列表，读取大模型列表时兜底并置顶补齐。
pub const ALIBABA_TOKEN_PLAN_MODELS: [&str; 17] = [
    "auto",
    "qwen4-max",
    "qwen4-max-preview",
    "qwen3.8-max",
    "qwen3.8-flash",
    "qwen3.7-max",
    "qwen3.7-plus",
    "qwen3.6-flash",
    "qwen3-8b",
    "qwen-flash-2025-07-28",
    "deepseek-v4.1-flash",
    "deepseek-v4.1-flash-1017",
    "deepseek-v4-pro",
    "deepseek-v4-pro-0813",
    "deepseek-v4-flash-0731",
    "glm-5.3",
    "glm-5.2",
];

/// 火山方舟按量端点（`*.volces.com/api/v3`）常用大模型预设（含小智测速报告参考模型）。
pub const ARK_LLM_PRESET_MODELS: [&str; 1] = ["doubao-seed-2-0-mini-260215"];

/// 火山方舟 Coding Plan / Agent Plan 套餐可用模型（对齐 `yetone/magpie` `arkPlanModels`）：
/// `/api/coding/v3` 的 `/models` 会返回套餐不可用的通用模型、`/api/plan/v3` 返回 404，统一置顶并兜底。
pub const ARK_PLAN_MODELS: [&str; 16] = [
    "ark-code-latest",
    "doubao-seed-evolving",
    "doubao-seed-2.1-pro",
    "doubao-seed-2.1-lite",
    "doubao-seed-2.0-mini",
    "doubao-seed-2-0-mini-260215",
    "minimax-m3",
    "glm-5.3",
    "glm-5.3-flash",
    "deepseek-v4.1-flash",
    "deepseek-v4.1-flash-economy",
    "deepseek-v4-flash",
    "deepseek-v4-pro",
    "kimi-k2.8-preview",
    "kimi-k3",
    "kimi-k3.1-pro",
];
