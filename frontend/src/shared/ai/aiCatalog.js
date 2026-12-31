// AI 供应商、协议线型与用途槽位前端只读目录客户端及纯离线匹配函数（零盲发、零外泄 Key）。
import { getJson } from "../../api/client.js";

const MIN_KEY_PREFIX_BYTES = 4;

const FORBIDDEN_SECRET_QUERY_KEYS = new Set([
  "key",
  "api_key",
  "api-key",
  "apikey",
  "token",
  "access_token",
  "auth",
  "secret",
  "password",
  "x-goog-api-key",
  "x-api-key",
]);

const utf8Encoder = new TextEncoder();

/**
 * 内置协议子集兜底目录（仅含账本账号对应协议族厂商与 8 个槽位规则，不含无对应账本协议的语音专用厂商与完整静态模型列表；
 * 实时运行以 `GET /api/ai-providers/catalog` 返回值为准，此处确保离线环境、SSR 与未 mock 目录接口的单测照常可用）。
 */
export const FALLBACK_AI_CATALOG = Object.freeze({
  version: 1,
  wires: Object.freeze([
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
    "decide_systemone",
  ]),
  vendors: Object.freeze([
    {
      id: "openrouter",
      name: "OpenRouter",
      legacy_protocol: "openrouter",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: ["sk-or-"],
      discovery: "openai_models",
      official_only: false,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "官方（openrouter.ai）",
          endpoints: [
            { wire: "openai_chat", base_url: "https://openrouter.ai/api/v1" },
            { wire: "openai_images", base_url: "https://openrouter.ai/api/v1" },
            { wire: "decide_openrouter", base_url: "https://openrouter.ai/api/alpha/decisions" },
          ],
          extra_allowed_origins: [],
        },
      ],
      static_models: [],
    },
    {
      id: "typesafe",
      name: "TypeSafe 官方直连",
      legacy_protocol: "typesafe",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "openai_models",
      official_only: true,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "官方直连（api.typesafe.ai）",
          endpoints: [{ wire: "decide_systemone", base_url: "https://api.typesafe.ai/v1" }],
          extra_allowed_origins: [],
        },
      ],
      static_models: [
        { id: "jev-latest", label: "TypeSafe Jev 最新稳定版（仅决策功能）", capabilities: [] },
        { id: "jev-preview", label: "TypeSafe Jev 预览版（仅决策功能）", capabilities: [] },
        { id: "jev-1.16.0", label: "TypeSafe Jev 1.16.0 LTS（仅决策功能）", capabilities: [] },
        { id: "jev-1.14.0", label: "TypeSafe Jev 1.14.0（仅决策功能）", capabilities: [] },
        { id: "jev-1.13.0", label: "TypeSafe Jev 1.13.0（仅决策功能）", capabilities: [] },
      ],
    },
    {
      id: "openai",
      name: "OpenAI",
      legacy_protocol: "openai_compat",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: ["sk-proj-", "sk-"],
      discovery: "openai_models",
      official_only: false,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "官方（api.openai.com）",
          endpoints: [
            { wire: "openai_chat", base_url: "https://api.openai.com/v1" },
            { wire: "openai_images", base_url: "https://api.openai.com/v1" },
            { wire: "openai_speech", base_url: "https://api.openai.com/v1" },
            { wire: "openai_transcribe", base_url: "https://api.openai.com/v1" },
          ],
          extra_allowed_origins: [],
        },
      ],
      static_models: [],
    },
    {
      id: "dashscope",
      name: "阿里云百炼 DashScope",
      legacy_protocol: "dashscope",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: ["sk-sp-", "sk-"],
      discovery: "openai_models",
      official_only: false,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "cn_beijing",
          label: "中国内地（阿里云百炼 · dashscope.aliyuncs.com）",
          endpoints: [
            { wire: "openai_chat", base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1" },
            { wire: "dashscope_async_image", base_url: "https://dashscope.aliyuncs.com/api/v1" },
            { wire: "dashscope_tts", base_url: "https://dashscope.aliyuncs.com/api/v1" },
          ],
          extra_allowed_origins: [],
        },
        {
          id: "cn_qianwen_maas",
          label: "中国内地（千问开放平台 · maas.qianwenaiapi.com）",
          endpoints: [
            { wire: "openai_chat", base_url: "https://maas.qianwenaiapi.com/compatible-mode/v1" },
            { wire: "dashscope_async_image", base_url: "https://maas.qianwenaiapi.com/api/v1" },
            { wire: "dashscope_tts", base_url: "https://maas.qianwenaiapi.com/api/v1" },
          ],
          extra_allowed_origins: [],
        },
        {
          id: "intl_singapore",
          label: "国际站（新加坡 · dashscope-intl.aliyuncs.com）",
          endpoints: [
            { wire: "openai_chat", base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1" },
            { wire: "dashscope_async_image", base_url: "https://dashscope-intl.aliyuncs.com/api/v1" },
            { wire: "dashscope_tts", base_url: "https://dashscope-intl.aliyuncs.com/api/v1" },
          ],
          extra_allowed_origins: ["https://ap-southeast-1.maas.qwencloudapi.com"],
        },
        {
          id: "token_plan",
          label: "百炼 / 千问 Token Plan 套餐（仅对话，不支持生图与语音）",
          endpoints: [
            { wire: "openai_chat", base_url: "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1" },
          ],
          extra_allowed_origins: [
            "https://token-plan.maas.qianwenaiapi.com",
            "https://token-plan.maas.qwencloudapi.com",
            "https://token-plan.ap-southeast-1.maas.aliyuncs.com",
          ],
        },
      ],
      static_models: [],
    },
    {
      id: "gemini",
      name: "Google Gemini 原生接口",
      legacy_protocol: "gemini_native",
      keys_url: null,
      auth_scheme: "x_goog_api_key",
      key_shape: "api_key",
      key_prefix_hints: ["AIza"],
      discovery: "gemini_paged_models",
      official_only: false,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "官方（generativelanguage.googleapis.com）",
          endpoints: [{ wire: "gemini_generate", base_url: "https://generativelanguage.googleapis.com" }],
          extra_allowed_origins: [],
        },
      ],
      static_models: [],
    },
    {
      id: "siliconflow",
      name: "硅基流动 SiliconFlow",
      legacy_protocol: "openai_compat",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: ["sk-"],
      discovery: "openai_models",
      official_only: false,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "cn",
          label: "中国内地（api.siliconflow.cn）",
          endpoints: [
            { wire: "openai_chat", base_url: "https://api.siliconflow.cn/v1" },
            { wire: "openai_images", base_url: "https://api.siliconflow.cn/v1" },
            { wire: "openai_speech", base_url: "https://api.siliconflow.cn/v1" },
            { wire: "openai_transcribe", base_url: "https://api.siliconflow.cn/v1" },
          ],
          extra_allowed_origins: [],
        },
      ],
      static_models: [],
    },
    {
      id: "custom_openai_compat",
      name: "OpenAI 兼容中转（自定义地址）",
      legacy_protocol: "openai_compat",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "openai_models",
      official_only: false,
      is_local: false,
      gateway_preset: null,
      regions: [],
      static_models: [],
    },
    {
      id: "magpie",
      name: "Magpie（本机聚合网关）",
      legacy_protocol: "local_gateway",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "magpie_models_with_image_kind",
      official_only: false,
      is_local: true,
      gateway_preset: "magpie",
      regions: [
        {
          id: "loopback",
          label: "本机回环（127.0.0.1:3425）",
          endpoints: [
            { wire: "openai_chat", base_url: "http://127.0.0.1:3425/v1" },
            { wire: "openai_images", base_url: "http://127.0.0.1:3425/v1" },
            { wire: "openai_speech", base_url: "http://127.0.0.1:3425/v1" },
            { wire: "openai_transcribe", base_url: "http://127.0.0.1:3425/v1" },
          ],
          extra_allowed_origins: [],
        },
      ],
      static_models: [],
    },
    {
      id: "ollama",
      name: "Ollama（本机模型服务）",
      legacy_protocol: "local_gateway",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "ollama_tags",
      official_only: false,
      is_local: true,
      gateway_preset: "ollama",
      regions: [
        {
          id: "loopback",
          label: "本机回环（127.0.0.1:11434）",
          endpoints: [{ wire: "openai_chat", base_url: "http://127.0.0.1:11434/v1" }],
          extra_allowed_origins: [],
        },
      ],
      static_models: [],
    },
    {
      id: "one_api",
      name: "One API / New API（本机聚合网关）",
      legacy_protocol: "local_gateway",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "openai_models",
      official_only: false,
      is_local: true,
      gateway_preset: "one_api",
      regions: [
        {
          id: "loopback",
          label: "本机回环（127.0.0.1:3000）",
          endpoints: [
            { wire: "openai_chat", base_url: "http://127.0.0.1:3000/v1" },
            { wire: "openai_images", base_url: "http://127.0.0.1:3000/v1" },
            { wire: "openai_speech", base_url: "http://127.0.0.1:3000/v1" },
            { wire: "openai_transcribe", base_url: "http://127.0.0.1:3000/v1" },
          ],
          extra_allowed_origins: [],
        },
      ],
      static_models: [],
    },
    {
      id: "custom_loopback",
      name: "自定义本机回环网关",
      legacy_protocol: "local_gateway",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "openai_models",
      official_only: false,
      is_local: true,
      gateway_preset: "custom_loopback",
      regions: [
        {
          id: "loopback",
          label: "本机回环（默认 127.0.0.1:8080；兼容 127.0.0.1:1234）",
          endpoints: [
            { wire: "openai_chat", base_url: "http://127.0.0.1:8080/v1" },
            { wire: "openai_images", base_url: "http://127.0.0.1:8080/v1" },
            { wire: "openai_speech", base_url: "http://127.0.0.1:8080/v1" },
            { wire: "openai_transcribe", base_url: "http://127.0.0.1:8080/v1" },
            { wire: "decide_systemone", base_url: "http://127.0.0.1:8080/v1" },
          ],
          extra_allowed_origins: ["http://127.0.0.1:1234"],
        },
      ],
      static_models: [],
    },
    {
      id: "doubao",
      name: "豆包流式语音（火山引擎 OpenSpeech）",
      legacy_protocol: "doubao_ws",
      keys_url: null,
      auth_scheme: "doubao_api_key_or_pair",
      key_shape: "app_id_and_token",
      key_prefix_hints: [],
      discovery: "static_list",
      official_only: false,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "火山引擎 OpenSpeech（openspeech.bytedance.com）",
          endpoints: [
            { wire: "doubao_asr_ws", base_url: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async" },
            { wire: "doubao_tts_ws", base_url: "wss://openspeech.bytedance.com/api/v3/tts/bidirection" },
          ],
          extra_allowed_origins: [],
        },
      ],
      static_models: [
        { id: "volc.bigasr.sauc.duration", label: "豆包流式识别 1.0 · 小时版", capabilities: ["asr"] },
        { id: "volc.bigasr.sauc.concurrent", label: "豆包流式识别 1.0 · 并发版", capabilities: ["asr"] },
        { id: "volc.seedasr.sauc.duration", label: "豆包流式识别 2.0 · 小时版", capabilities: ["asr"] },
        { id: "volc.seedasr.sauc.concurrent", label: "豆包流式识别 2.0 · 并发版", capabilities: ["asr"] },
        { id: "seed-tts-2.0", label: "豆包语音合成 2.0", capabilities: ["tts"] },
        { id: "seed-tts-1.0", label: "豆包语音合成 1.0", capabilities: ["tts"] },
        { id: "volc.service_type.10029", label: "豆包大模型语音合成 · 并发版", capabilities: ["tts"] },
      ],
    },
    {
      id: "edge_tts",
      name: "微软 Edge 在线朗读（免密钥）",
      legacy_protocol: "edge_tts",
      keys_url: null,
      auth_scheme: "none",
      key_shape: "none",
      key_prefix_hints: [],
      discovery: "static_list",
      official_only: true,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "微软 Edge 在线朗读（speech.platform.bing.com）",
          endpoints: [
            {
              wire: "edge_tts",
              base_url: "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
            },
          ],
          extra_allowed_origins: [],
        },
      ],
      static_models: [{ id: "edge-tts", label: "微软 Edge 在线朗读（免密钥）", capabilities: ["tts"] }],
    },
    {
      id: "deepgram",
      name: "Deepgram",
      legacy_protocol: "deepgram",
      keys_url: null,
      auth_scheme: "authorization_token",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "static_list",
      official_only: true,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "官方（api.deepgram.com）",
          endpoints: [
            { wire: "deepgram_asr_ws", base_url: "wss://api.deepgram.com/v1/listen" },
            { wire: "deepgram_tts", base_url: "https://api.deepgram.com/v1/speak" },
          ],
          extra_allowed_origins: ["https://api.deepgram.com"],
        },
      ],
      static_models: [
        { id: "nova-2", label: "Nova-2（中文流式识别）", capabilities: ["asr"] },
        { id: "nova-3", label: "Nova-3（中文流式识别，支持热词）", capabilities: ["asr"] },
        { id: "aura-2-thalia-en", label: "Aura-2 Thalia（英文朗读 · 女声）", capabilities: ["tts"] },
        { id: "aura-2-andromeda-en", label: "Aura-2 Andromeda（英文朗读 · 女声）", capabilities: ["tts"] },
        { id: "aura-2-helena-en", label: "Aura-2 Helena（英文朗读 · 女声）", capabilities: ["tts"] },
        { id: "aura-2-apollo-en", label: "Aura-2 Apollo（英文朗读 · 男声）", capabilities: ["tts"] },
        { id: "aura-2-arcas-en", label: "Aura-2 Arcas（英文朗读 · 男声）", capabilities: ["tts"] },
        { id: "aura-asteria-en", label: "Aura-1 Asteria（英文朗读 · 女声）", capabilities: ["tts"] },
      ],
    },
    {
      id: "fish_audio",
      name: "Fish Audio 语音合成",
      legacy_protocol: "fish_audio",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "static_list",
      official_only: true,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "官方（api.fish.audio）",
          endpoints: [{ wire: "fish_tts", base_url: "https://api.fish.audio" }],
          extra_allowed_origins: [],
        },
      ],
      static_models: [
        { id: "s3-pro-free", label: "S3 Pro 免费版", capabilities: ["tts"] },
        { id: "s3-pro", label: "S3 Pro（付费）", capabilities: ["tts"] },
        { id: "s2.1-pro-free", label: "S2.1 Pro 免费版", capabilities: ["tts"] },
        { id: "s2.1-pro", label: "S2.1 Pro（付费）", capabilities: ["tts"] },
      ],
    },
    {
      id: "elevenlabs",
      name: "ElevenLabs 语音合成",
      legacy_protocol: "elevenlabs",
      keys_url: null,
      auth_scheme: "xi_api_key",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "static_list",
      official_only: true,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "官方（api.elevenlabs.io）",
          endpoints: [{ wire: "elevenlabs_tts", base_url: "https://api.elevenlabs.io" }],
          extra_allowed_origins: [],
        },
      ],
      static_models: [
        { id: "eleven_multilingual_v2", label: "Multilingual v2（多语言，含中文）", capabilities: ["tts"] },
        { id: "eleven_flash_v2_5", label: "Flash v2.5（低延迟，含中文）", capabilities: ["tts"] },
      ],
    },
    {
      id: "assemblyai",
      name: "AssemblyAI 语音识别",
      legacy_protocol: "assemblyai",
      keys_url: null,
      auth_scheme: "authorization_raw",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "static_list",
      official_only: true,
      is_local: false,
      gateway_preset: null,
      regions: [
        {
          id: "default",
          label: "官方（streaming.assemblyai.com）",
          endpoints: [{ wire: "assemblyai_asr_ws", base_url: "wss://streaming.assemblyai.com/v3/ws" }],
          extra_allowed_origins: ["https://api.assemblyai.com"],
        },
      ],
      static_models: [
        { id: "assemblyai-stt-3-7-realtime-agent", label: "STT 3.7 Realtime Agent（中文流式识别，推荐）", capabilities: ["asr"] },
        { id: "assemblyai-stt-3-7-realtime", label: "STT 3.7 Realtime（中文流式识别）", capabilities: ["asr"] },
        { id: "universal-3-6-pro", label: "Universal 3.6 Pro（中文流式识别）", capabilities: ["asr"] },
      ],
    },
    {
      id: "gpt_sovits",
      name: "GPT-SoVITS / IndexTTS（自建流式声音克隆）",
      legacy_protocol: "gpt_sovits",
      keys_url: null,
      auth_scheme: "authorization_bearer",
      key_shape: "api_key",
      key_prefix_hints: [],
      discovery: "static_list",
      official_only: false,
      is_local: true,
      gateway_preset: null,
      regions: [
        {
          id: "loopback",
          label: "本机自建克隆（127.0.0.1:9880；IndexTTS 127.0.0.1:9881）",
          endpoints: [{ wire: "local_engine", base_url: "http://127.0.0.1:9880" }],
          extra_allowed_origins: ["http://127.0.0.1:9881"],
        },
      ],
      static_models: [
        { id: "gpt-sovits", label: "GPT-SoVITS api_v2.py（自建流式克隆）", capabilities: ["tts"] },
        { id: "indextts", label: "IndexTTS / IndexTTS2（自建流式克隆）", capabilities: ["tts"] },
      ],
    },
  ]),
  slots: Object.freeze([
    {
      id: "draw_image",
      label: "画板生图 / 改图",
      accepted_wires: ["openai_images", "openai_chat", "gemini_generate", "dashscope_async_image"],
      accepted_legacy_protocols: ["openrouter", "dashscope", "openai_compat", "gemini_native", "local_gateway"],
      policies: ["no_token_plan_credential", "no_fallback"],
    },
    {
      id: "draw_text",
      label: "画板文本与微调",
      accepted_wires: ["openai_chat", "gemini_generate"],
      accepted_legacy_protocols: ["openrouter", "dashscope", "openai_compat", "gemini_native", "local_gateway"],
      policies: ["supports_single_layer_fallback"],
    },
    {
      id: "laser_feedback",
      label: "激光反馈分析",
      accepted_wires: ["decide_openrouter", "decide_systemone", "local_engine"],
      accepted_legacy_protocols: ["openrouter", "typesafe", "local_gateway"],
      policies: ["official_or_loopback_only", "no_fallback"],
    },
    {
      id: "voice_llm",
      label: "语音对话模型",
      accepted_wires: ["openai_chat"],
      accepted_legacy_protocols: ["openrouter", "dashscope", "openai_compat", "local_gateway"],
      policies: ["supports_single_layer_fallback"],
    },
    {
      id: "voice_vision",
      label: "语音视觉模型",
      accepted_wires: ["openai_chat", "local_engine"],
      accepted_legacy_protocols: ["openrouter", "dashscope", "openai_compat", "local_gateway"],
      policies: ["no_fallback"],
    },
    {
      id: "voice_tts",
      label: "语音合成 TTS",
      accepted_wires: ["openai_speech", "dashscope_tts", "doubao_tts_ws", "edge_tts", "fish_tts", "deepgram_tts", "elevenlabs_tts", "local_engine"],
      accepted_legacy_protocols: ["dashscope", "openai_compat", "local_gateway", "doubao_ws", "edge_tts", "gpt_sovits", "fish_audio", "deepgram", "elevenlabs"],
      policies: ["no_chat_only_gateway", "no_token_plan_credential", "no_fallback"],
    },
    {
      id: "voice_asr",
      label: "语音识别 ASR",
      accepted_wires: ["openai_transcribe", "dashscope_asr", "doubao_asr_ws", "deepgram_asr_ws", "assemblyai_asr_ws", "local_engine"],
      accepted_legacy_protocols: ["openai_compat", "local_gateway", "doubao_ws", "deepgram", "assemblyai"],
      policies: ["no_chat_only_gateway", "no_token_plan_credential", "no_fallback"],
    },
    {
      id: "voice_jev",
      label: "语音前置筛选",
      accepted_wires: ["decide_openrouter", "decide_systemone", "local_engine"],
      accepted_legacy_protocols: ["openrouter", "typesafe", "local_gateway"],
      policies: ["official_or_loopback_only", "no_fallback"],
    },
  ]),
});

let cachedCatalog = null;
let inflightCatalogPromise = null;

function isValidCatalogSnapshot(value) {
  return Boolean(
    value
      && typeof value === "object"
      && Array.isArray(value.vendors)
      && Array.isArray(value.slots),
  );
}

/** 同步读取已缓存的服务端目录（未加载时返回 `null`）。 */
export function peekAiCatalogCache() {
  return cachedCatalog;
}

/** 清空进程内目录缓存（供单测与会话切换重置）。 */
export function resetAiCatalogCache() {
  cachedCatalog = null;
  inflightCatalogPromise = null;
}

/**
 * 拉取后端只读目录 `GET /api/ai-providers/catalog` 并写入内存缓存；
 * 网络失败、非 200 或无桌面会话（403）时静默返回 `null`，绝不阻断面板使用。
 */
export async function fetchAiCatalog(options = {}) {
  const { force = false, ...reqOpts } = options || {};
  if (cachedCatalog && !force) {
    return cachedCatalog;
  }
  if (inflightCatalogPromise && !force) {
    return inflightCatalogPromise;
  }
  const task = (async () => {
    try {
      const res = await getJson("/api/ai-providers/catalog", { timeoutMs: 10_000, ...reqOpts });
      if (res?.ok && res?.data?.success && isValidCatalogSnapshot(res.data.result)) {
        cachedCatalog = res.data.result;
        return cachedCatalog;
      }
      return null;
    } catch {
      return null;
    } finally {
      inflightCatalogPromise = null;
    }
  })();
  inflightCatalogPromise = task;
  return task;
}

function findSlotInCatalog(catalog, slotId) {
  if (!Array.isArray(catalog?.slots)) return null;
  const needle = String(slotId || "").trim();
  if (!needle) return null;
  return catalog.slots.find((s) => s && s.id === needle) || null;
}

/** 从目录读取指定槽位允许的旧协议族列表（未命中返回空数组）。 */
export function allowedProtocolsFromCatalog(catalog, slotId) {
  const slot = findSlotInCatalog(catalog, slotId);
  return Array.isArray(slot?.accepted_legacy_protocols)
    ? [...slot.accepted_legacy_protocols]
    : [];
}

/** 从目录读取指定槽位是否支持单层备用模型。 */
export function slotAllowsFallbackFromCatalog(catalog, slotId) {
  const slot = findSlotInCatalog(catalog, slotId);
  if (!Array.isArray(slot?.policies)) return false;
  return slot.policies.includes("supports_single_layer_fallback") && !slot.policies.includes("no_fallback");
}

function slotCapabilityForLocalEngine(slotId) {
  switch (slotId) {
    case "voice_tts":
      return "tts";
    case "voice_asr":
      return "asr";
    case "voice_vision":
      return "vision";
    case "draw_image":
      return "image_gen";
    case "draw_text":
    case "voice_llm":
      return "chat";
    default:
      return "";
  }
}

function collectVendorWires(vendor) {
  const wires = new Set();
  if (!Array.isArray(vendor?.regions)) return wires;
  for (const region of vendor.regions) {
    if (!Array.isArray(region?.endpoints)) continue;
    for (const ep of region.endpoints) {
      if (typeof ep?.wire === "string" && ep.wire) {
        wires.add(ep.wire);
      }
    }
  }
  return wires;
}

function collectVendorStaticCapabilities(vendor) {
  const caps = new Set();
  if (!Array.isArray(vendor?.static_models)) return caps;
  for (const m of vendor.static_models) {
    if (!Array.isArray(m?.capabilities)) continue;
    for (const c of m.capabilities) {
      if (typeof c === "string" && c) caps.add(c);
    }
  }
  return caps;
}

/** 按槽位接受的协议线型与协议族，从目录筛选支持该槽位的厂商列表。 */
export function vendorsForSlot(catalog, slotId) {
  const slot = findSlotInCatalog(catalog, slotId);
  if (!slot || !Array.isArray(catalog?.vendors)) return [];

  const acceptedWires = new Set(Array.isArray(slot.accepted_wires) ? slot.accepted_wires : []);
  const acceptedProtocols = new Set(
    Array.isArray(slot.accepted_legacy_protocols) ? slot.accepted_legacy_protocols : [],
  );
  const localCap = slotCapabilityForLocalEngine(slot.id);

  return catalog.vendors.filter((vendor) => {
    if (!vendor || typeof vendor !== "object") return false;
    if (vendor.legacy_protocol && !acceptedProtocols.has(vendor.legacy_protocol)) {
      return false;
    }
    const vendorWires = collectVendorWires(vendor);
    if (vendorWires.size === 0) {
      if (vendor.legacy_protocol) {
        return acceptedProtocols.has(vendor.legacy_protocol);
      }
      if (vendor.is_local && acceptedWires.has("local_engine") && localCap) {
        return collectVendorStaticCapabilities(vendor).has(localCap);
      }
      return false;
    }
    if (vendorWires.size === 1 && vendorWires.has("local_engine") && !vendor.legacy_protocol) {
      if (!acceptedWires.has("local_engine")) return false;
      const staticCaps = collectVendorStaticCapabilities(vendor);
      return staticCaps.size > 0 ? Boolean(localCap && staticCaps.has(localCap)) : true;
    }
    for (const w of vendorWires) {
      if (acceptedWires.has(w)) return true;
    }
    return false;
  });
}

/** 为指定厂商与可选区域 ID 挑选默认基础地址（无区域或无端点时返回空串）。 */
export function pickVendorDefaultBaseUrl(vendor, regionId = "") {
  if (!vendor || typeof vendor !== "object") return "";
  const regions = Array.isArray(vendor.regions) ? vendor.regions : [];
  if (regions.length === 0) return "";
  const wanted = typeof regionId === "string" ? regionId.trim() : "";
  const region = (wanted && regions.find((r) => r && r.id === wanted)) || regions[0] || null;
  const endpoints = Array.isArray(region?.endpoints) ? region.endpoints : [];
  if (endpoints.length === 0) return "";
  return typeof endpoints[0]?.base_url === "string" ? endpoints[0].base_url : "";
}

function bytesStartsWith(haystack, prefix) {
  if (prefix.length === 0 || haystack.length < prefix.length) return false;
  for (let i = 0; i < prefix.length; i += 1) {
    if (haystack[i] !== prefix[i]) return false;
  }
  return true;
}

/**
 * 纯离线按 API Key 字节前缀给出可能匹配的厂商建议（最长前缀优先）。
 * 安全红线：短于 4 字节、含空白或控制字符一律返回空数组；绝不联网、绝不打印或持久化 `rawKey`。
 */
export function suggestVendorsByKeyPrefix(catalog, rawKey) {
  if (!Array.isArray(catalog?.vendors) || typeof rawKey !== "string") return [];
  const trimmed = rawKey.trim();
  if (!trimmed) return [];
  const keyBytes = utf8Encoder.encode(trimmed);
  if (keyBytes.length < MIN_KEY_PREFIX_BYTES) return [];
  for (let i = 0; i < keyBytes.length; i += 1) {
    const b = keyBytes[i];
    if (b <= 0x20 || b === 0x7f) return [];
  }

  let bestLen = 0;
  const matches = [];

  for (const vendor of catalog.vendors) {
    const hints = Array.isArray(vendor?.key_prefix_hints) ? vendor.key_prefix_hints : [];
    let vendorBest = 0;
    for (const hint of hints) {
      if (typeof hint !== "string" || !hint) continue;
      const hintBytes = utf8Encoder.encode(hint);
      if (hintBytes.length > vendorBest && bytesStartsWith(keyBytes, hintBytes)) {
        vendorBest = hintBytes.length;
      }
    }
    if (vendorBest === 0) continue;
    if (vendorBest > bestLen) {
      bestLen = vendorBest;
      matches.length = 0;
      matches.push(vendor);
    } else if (vendorBest === bestLen) {
      matches.push(vendor);
    }
  }

  return matches;
}

function isLoopbackHostname(hostname) {
  const clean = String(hostname || "").trim().replace(/^\[|\]$/g, "").toLowerCase();
  return clean === "127.0.0.1" || clean === "localhost" || clean === "::1";
}

function isPrivateOrLoopbackHostname(hostname) {
  const clean = String(hostname || "").trim().replace(/^\[|\]$/g, "").toLowerCase();
  if (isLoopbackHostname(clean)) return true;
  const v4 = clean.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (v4) {
    const parts = v4.slice(1).map(Number);
    if (parts.some((n) => n < 0 || n > 255)) return false;
    const [a, b] = parts;
    return (
      a === 127
      || a === 10
      || (a === 172 && b >= 16 && b <= 31)
      || (a === 192 && b === 168)
      || (a === 169 && b === 254)
      || (a === 100 && b >= 64 && b <= 127)
    );
  }
  if (!clean.includes(":")) return false;
  return /^f[cd][0-9a-f]{2}:/.test(clean) || /^fe[89ab][0-9a-f]:/.test(clean);
}

function effectivePort(parsedUrl) {
  if (parsedUrl.port) return parsedUrl.port;
  switch (parsedUrl.protocol) {
    case "https:":
    case "wss:":
      return "443";
    case "http:":
    case "ws:":
      return "80";
    default:
      return "";
  }
}

function rawPathHasTraversal(rawPath) {
  if (rawPath.includes("\\")) return true;
  for (let i = 0; i < rawPath.length; i += 1) {
    const code = rawPath.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) return true;
  }
  if (rawPath.split("/").some((seg) => seg === "." || seg === "..")) {
    return true;
  }
  return /%(?:2e|5c|00|2f|252e|255c|2500|252f)/i.test(rawPath);
}

function hasForbiddenSecretQuery(parsedUrl) {
  for (const [k] of parsedUrl.searchParams) {
    if (FORBIDDEN_SECRET_QUERY_KEYS.has(k.toLowerCase())) {
      return true;
    }
  }
  return false;
}

function parseSafeCandidateUrl(rawUrl) {
  if (typeof rawUrl !== "string") return { parsed: null, reason: "invalid" };
  const trimmed = rawUrl.trim();
  if (!trimmed) return { parsed: null, reason: "empty" };
  if (/[\s<>]/.test(trimmed)) return { parsed: null, reason: "whitespace_or_placeholder" };
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) return { parsed: null, reason: "control_char" };
  }
  const schemeMatch = /^(https|http|wss|ws):\/\//i.exec(trimmed);
  if (!schemeMatch) return { parsed: null, reason: "scheme" };
  if (trimmed.includes("#")) return { parsed: null, reason: "fragment" };

  const afterScheme = trimmed.slice(schemeMatch[0].length);
  const qIdx = afterScheme.indexOf("?");
  const beforeQuery = qIdx >= 0 ? afterScheme.slice(0, qIdx) : afterScheme;
  if (beforeQuery.includes("\\")) return { parsed: null, reason: "traversal" };

  const slashIdx = beforeQuery.indexOf("/");
  const authority = slashIdx >= 0 ? beforeQuery.slice(0, slashIdx) : beforeQuery;
  if (authority.includes("@")) return { parsed: null, reason: "userinfo" };
  if (slashIdx >= 0 && rawPathHasTraversal(beforeQuery.slice(slashIdx))) {
    return { parsed: null, reason: "traversal" };
  }

  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { parsed: null, reason: "syntax" };
  }
  if (parsed.username || parsed.password || parsed.hash || !parsed.hostname) {
    return { parsed: null, reason: "userinfo" };
  }
  if (hasForbiddenSecretQuery(parsed)) {
    return { parsed: null, reason: "secret_query" };
  }
  return { parsed, reason: "" };
}

function originMatches(inputUrl, targetUrl, isLocal) {
  if (inputUrl.protocol !== targetUrl.protocol) return false;
  if (!inputUrl.hostname || !targetUrl.hostname) return false;
  if (effectivePort(inputUrl) !== effectivePort(targetUrl)) return false;
  const inHost = inputUrl.hostname.toLowerCase();
  const targetHost = targetUrl.hostname.toLowerCase();
  if (inHost === targetHost) return true;
  return Boolean(isLocal) && isLoopbackHostname(inHost) && isLoopbackHostname(targetHost);
}

function pathMatchesEndpoint(inPath, epPath) {
  if (!epPath) return [2, 0];
  if (inPath === epPath) return [3, epPath.length];
  if (inPath.startsWith(`${epPath}/`)) return [3, epPath.length];
  if (!inPath) return [1, 0];
  return null;
}

function rankGreater(a, b) {
  if (!b) return true;
  if (a[0] !== b[0]) return a[0] > b[0];
  return a[1] > b[1];
}

/**
 * 纯离线按源站（协议 + 主机 + 有效端口）与段边界路径前缀匹配目录中的 `{ vendor, region }`。
 * 拒绝明文 http 降级、伪域名、userinfo、`#` 片段、路径穿越与敏感查询参数（如 `?key=` / `?api-key=`）。
 */
export function matchVendorByUrl(catalog, rawUrl) {
  if (!Array.isArray(catalog?.vendors)) return null;
  const { parsed } = parseSafeCandidateUrl(rawUrl);
  if (!parsed) return null;

  const inPath = parsed.pathname.replace(/\/+$/, "");
  let best = null;

  for (const vendor of catalog.vendors) {
    const regions = Array.isArray(vendor?.regions) ? vendor.regions : [];
    for (const region of regions) {
      const endpoints = Array.isArray(region?.endpoints) ? region.endpoints : [];
      for (const ep of endpoints) {
        if (typeof ep?.base_url !== "string" || !ep.base_url) continue;
        let epParsed;
        try {
          epParsed = new URL(ep.base_url);
        } catch {
          continue;
        }
        if (!originMatches(parsed, epParsed, vendor.is_local)) continue;
        const epPath = epParsed.pathname.replace(/\/+$/, "");
        const rank = pathMatchesEndpoint(inPath, epPath);
        if (rank && rankGreater(rank, best?.rank)) {
          best = { rank, vendor, region };
        }
      }
      const extras = Array.isArray(region?.extra_allowed_origins) ? region.extra_allowed_origins : [];
      for (const extra of extras) {
        if (typeof extra !== "string" || !extra) continue;
        let extraParsed;
        try {
          extraParsed = new URL(extra);
        } catch {
          continue;
        }
        if (!originMatches(parsed, extraParsed, vendor.is_local)) continue;
        const rank = [0, 0];
        if (rankGreater(rank, best?.rank)) {
          best = { rank, vendor, region };
        }
      }
    }
  }

  return best ? { vendor: best.vendor, region: best.region } : null;
}

/** 计算指定供应商（按 `vendorId` 与实际 `protocol`）在当前目录中可绑定的兼容用途槽位列表。 */
export function compatibleSlotsForVendor(catalog, vendorId, protocol = "") {
  const slots = Array.isArray(catalog?.slots) ? catalog.slots : [];
  if (slots.length === 0) return [];
  const vid = typeof vendorId === "string" ? vendorId.trim() : "";
  const proto = typeof protocol === "string" ? protocol.trim() : "";
  const vendor = vid && Array.isArray(catalog?.vendors)
    ? catalog.vendors.find((v) => v && v.id === vid) || null
    : null;

  if (proto) {
    const byProto = slots.filter(
      (slot) => Array.isArray(slot?.accepted_legacy_protocols) && slot.accepted_legacy_protocols.includes(proto),
    );
    if (vendor && (!vendor.legacy_protocol || vendor.legacy_protocol === proto)) {
      return byProto.filter((slot) => vendorsForSlot(catalog, slot.id).some((v) => v.id === vendor.id));
    }
    return byProto;
  }

  if (vendor) {
    return slots.filter((slot) => vendorsForSlot(catalog, slot.id).some((v) => v.id === vendor.id));
  }
  return [];
}

function stripCommonEndpointSuffix(pathname) {
  let path = String(pathname || "").replace(/\/+$/, "");
  for (const suffix of [
    "/chat/completions",
    "/images/generations",
    "/images/edits",
    "/audio/transcriptions",
    "/audio/speech",
    "/v1beta/models",
    "/models",
    "/api/tags",
    "/api/show",
    "/systemone",
    "/decisions",
  ]) {
    if (path.endsWith(suffix)) {
      path = path.slice(0, -suffix.length).replace(/\/+$/, "");
      break;
    }
  }
  return path;
}

function stripGptSovitsSuffix(pathname) {
  const path = String(pathname || "").replace(/\/+$/, "");
  if (path.endsWith("/tts")) {
    return path.slice(0, -4).replace(/\/+$/, "");
  }
  return path;
}

function summarizeMatchedVendor(vendor, region) {
  const regionText = region?.label ? ` · ${region.label}` : "";
  if (vendor.legacy_protocol === "typesafe") {
    return `已识别：${vendor.name}${regionText}（保存后和刷新时各发 1 次免费只读请求，手动测试连接会发 1 次最小决策请求，可能产生极少量费用）`;
  }
  if (
    vendor.legacy_protocol === "doubao_ws"
    || vendor.legacy_protocol === "edge_tts"
    || vendor.legacy_protocol === "gpt_sovits"
    || vendor.legacy_protocol === "deepgram"
    || vendor.legacy_protocol === "fish_audio"
    || vendor.legacy_protocol === "elevenlabs"
    || vendor.legacy_protocol === "assemblyai"
  ) {
    return `已识别：${vendor.name}${regionText}（模型列表读取内置预设，不自动发网络请求）`;
  }
  return `已识别：${vendor.name}${regionText}（测连与刷新仅发免费只读校验）`;
}

/**
 * 供「只粘地址」模式使用的纯离线解析助手（零网络请求）：
 * - 命中目录厂商时返回对应厂商、区域与规范化 `base_url`；
 * - 未命中时按回环 / 公网 HTTPS / WebSocket 分别离线归类，明确说明探测与预设规则；
 * - 对明文 HTTP / WS 降级、敏感查询参数、内嵌账号密码、片段或路径穿越给出直白拦截原因。
 */
export function analyzePastedProviderUrl(catalog, rawUrl) {
  const raw = typeof rawUrl === "string" ? rawUrl.trim() : "";
  if (!raw) return { ok: false, empty: true, error: "" };

  const { parsed, reason } = parseSafeCandidateUrl(raw);
  if (!parsed) {
    const messages = {
      secret_query: "地址查询参数不能携带密钥，请只粘贴接口地址，把 Key 填在密钥栏。",
      userinfo: "接口地址不能包含账号或密码。",
      fragment: "接口地址不能包含 # 片段。",
      traversal: "接口地址包含非法路径跳转片段。",
      whitespace_or_placeholder: "接口地址包含空白或未替换的占位符。",
      scheme: "接口地址须以 https://、wss:// 或本机 http:// / ws:// 开头。",
    };
    return {
      ok: false,
      empty: false,
      error: messages[reason] || "接口地址格式无效，请检查后重试。",
    };
  }

  const loopback = isLoopbackHostname(parsed.hostname);
  const isWsScheme = parsed.protocol === "ws:" || parsed.protocol === "wss:";
  if (parsed.protocol === "ws:" && !loopback) {
    return {
      ok: false,
      empty: false,
      error: "非本机回环 WebSocket 地址须使用 wss://，已拦截明文 ws:// 地址。",
    };
  }

  const isPrivateHttpGptSovitsCandidate =
    parsed.protocol === "http:"
    && !loopback
    && isPrivateOrLoopbackHostname(parsed.hostname)
    && (
      parsed.port === "9880"
      || parsed.port === "9881"
      || parsed.pathname.replace(/\/+$/, "").endsWith("/tts")
    );

  if (parsed.protocol === "http:" && !loopback && !isPrivateHttpGptSovitsCandidate) {
    return {
      ok: false,
      empty: false,
      error: "非本机回环地址须使用 https://，已拦截明文 http:// 地址。",
    };
  }

  const hit = matchVendorByUrl(catalog, raw);
  if (hit) {
    const { vendor, region } = hit;
    if (!vendor.legacy_protocol) {
      if (vendor.is_local && loopback && !isWsScheme) {
        const cleanBase = `${parsed.origin}${stripCommonEndpointSuffix(parsed.pathname)}`;
        return {
          ok: true,
          kind: "matched_local",
          vendor,
          region,
          vendor_id: "custom_loopback",
          region_id: "loopback",
          protocol: "local_gateway",
          gateway_preset: "custom_loopback",
          key_requirement: "optional",
          base_url: cleanBase,
          suggested_name: vendor.name,
          summary: `已识别：${vendor.name}（${region?.label || "本机回环"}）`,
        };
      }
      return {
        ok: false,
        empty: false,
        error: `「${vendor.name}」为专用内置服务，无需在此添加账号。`,
      };
    }

    const defaultUrl = pickVendorDefaultBaseUrl(vendor, region?.id);
    let normalizedUrl = defaultUrl;
    if (vendor.legacy_protocol === "doubao_ws") {
      const cleanInPath = parsed.pathname.replace(/\/+$/, "");
      const matchedEp = (region?.endpoints || []).find((ep) => {
        try {
          const epPath = new URL(ep.base_url).pathname.replace(/\/+$/, "");
          return cleanInPath === epPath || cleanInPath.startsWith(`${epPath}/`);
        } catch {
          return false;
        }
      });
      normalizedUrl = matchedEp ? matchedEp.base_url : (defaultUrl || `${parsed.origin}${cleanInPath}`);
    } else if (vendor.legacy_protocol === "gpt_sovits") {
      normalizedUrl = `${parsed.origin}${stripGptSovitsSuffix(parsed.pathname)}`;
    } else if (vendor.legacy_protocol === "assemblyai") {
      // 粘贴的是整段识别域名（api.assemblyai.com）时，保存流式识别地址
      normalizedUrl = defaultUrl;
    } else if (defaultUrl) {
      try {
        const defParsed = new URL(defaultUrl);
        if (
          parsed.hostname.toLowerCase() !== defParsed.hostname.toLowerCase()
          || effectivePort(parsed) !== effectivePort(defParsed)
        ) {
          const cleanPath = stripCommonEndpointSuffix(parsed.pathname);
          normalizedUrl = `${parsed.origin}${cleanPath || defParsed.pathname.replace(/\/+$/, "")}`;
        }
      } catch {
        normalizedUrl = defaultUrl;
      }
    } else {
      normalizedUrl = `${parsed.origin}${stripCommonEndpointSuffix(parsed.pathname)}`;
    }

    const optionalPresets = new Set(["ollama", "magpie", "custom_loopback"]);
    const allowsOptional =
      vendor.legacy_protocol === "edge_tts"
      || vendor.legacy_protocol === "gpt_sovits"
      || (vendor.is_local && optionalPresets.has(vendor.gateway_preset || ""));
    return {
      ok: true,
      kind: "matched",
      vendor,
      region,
      vendor_id: vendor.id,
      region_id: region?.id || "",
      protocol: vendor.legacy_protocol,
      gateway_preset: vendor.gateway_preset || "",
      key_requirement: allowsOptional ? "optional" : "required",
      base_url: normalizedUrl,
      suggested_name: vendor.name,
      summary: summarizeMatchedVendor(vendor, region),
    };
  }

  if (isWsScheme) {
    const cleanWsBase = `${parsed.origin}${parsed.pathname.replace(/\/+$/, "")}`;
    return {
      ok: true,
      kind: "fallback_doubao_ws",
      vendor: null,
      region: null,
      vendor_id: "",
      region_id: "",
      protocol: "doubao_ws",
      gateway_preset: "",
      key_requirement: "required",
      base_url: cleanWsBase,
      suggested_name: "豆包流式语音",
      summary: "未命中内置服务商，归为「豆包流式语音」（模型列表读取内置预设，不自动发网络请求）",
    };
  }

  if (isPrivateHttpGptSovitsCandidate) {
    const cleanCloneBase = `${parsed.origin}${stripGptSovitsSuffix(parsed.pathname)}`;
    return {
      ok: true,
      kind: "fallback_gpt_sovits",
      vendor: null,
      region: null,
      vendor_id: "",
      region_id: "",
      protocol: "gpt_sovits",
      gateway_preset: "",
      key_requirement: "optional",
      base_url: cleanCloneBase,
      suggested_name: "自建声音克隆",
      summary: "识别为局域网自建声音克隆地址，归为「GPT-SoVITS / IndexTTS」（不自动发网络请求）",
    };
  }

  const cleanBase = `${parsed.origin}${stripCommonEndpointSuffix(parsed.pathname)}`;
  if (loopback) {
    return {
      ok: true,
      kind: "fallback_loopback",
      vendor: null,
      region: null,
      vendor_id: "custom_loopback",
      region_id: "loopback",
      protocol: "local_gateway",
      gateway_preset: "custom_loopback",
      key_requirement: "optional",
      base_url: cleanBase,
      suggested_name: "本机回环网关",
      summary: "未命中内置预设，归为「本机回环网关」（仅发免费 /models 校验，不发计费请求）",
    };
  }

  return {
    ok: true,
    kind: "fallback_openai_compat",
    vendor: null,
    region: null,
    vendor_id: "custom_openai_compat",
    region_id: "",
    protocol: "openai_compat",
    gateway_preset: "",
    key_requirement: "required",
    base_url: cleanBase,
    suggested_name: "",
    summary: "未命中内置服务商，归为「OpenAI 兼容」（仅发免费 /models 校验，不发计费请求）",
  };
}
