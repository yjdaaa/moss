// 统一模型供应商账本（Provider Registry）前端协议元数据、纯逻辑校验与单项 API 客户端（PR-06）。
// 具体实现已按职责拆分至同目录子模块，本入口保留协议元数据表并完整重导出全部既有导出。

export const AI_PROVIDER_PROTOCOLS = Object.freeze([
  {
    id: "openrouter",
    label: "OpenRouter",
    shortLabel: "OpenRouter",
    defaultBaseUrl: "https://openrouter.ai/api/v1",
    allowsOptionalKey: false,
    keyPlaceholder: "sk-or-...",
  },
  {
    id: "typesafe",
    label: "TypeSafe 官方直连",
    shortLabel: "TypeSafe",
    defaultBaseUrl: "https://api.typesafe.ai/v1",
    allowsOptionalKey: false,
    supportsHttpTest: true,
    usesStaticPresetModels: false,
    keyPlaceholder: "输入 TypeSafe API Key",
  },
  {
    id: "dashscope",
    label: "阿里云百炼 DashScope",
    shortLabel: "阿里云百炼",
    defaultBaseUrl: "https://dashscope.aliyuncs.com",
    allowsOptionalKey: false,
    supportsHttpTest: true,
    usesStaticPresetModels: false,
    keyPlaceholder: "sk-...",
  },
  {
    id: "openai_compat",
    label: "OpenAI 兼容中转",
    shortLabel: "OpenAI 兼容",
    defaultBaseUrl: "https://api.openai.com/v1",
    allowsOptionalKey: false,
    supportsHttpTest: true,
    usesStaticPresetModels: false,
    keyPlaceholder: "sk-...",
  },
  {
    id: "local_gateway",
    label: "本机聚合网关（Ollama / Magpie / One-API 等）",
    shortLabel: "本机网关",
    defaultBaseUrl: "http://127.0.0.1:11434/v1",
    allowsOptionalKey: true,
    supportsHttpTest: true,
    usesStaticPresetModels: false,
    keyPlaceholder: "本机免密可留空；如需 Token 再填",
  },
  {
    id: "gemini_native",
    label: "Google Gemini 原生接口",
    shortLabel: "Gemini 原生",
    defaultBaseUrl: "https://generativelanguage.googleapis.com",
    allowsOptionalKey: false,
    supportsHttpTest: true,
    usesStaticPresetModels: false,
    keyPlaceholder: "AIza...",
  },
  {
    id: "doubao_ws",
    label: "豆包流式语音（火山引擎 OpenSpeech）",
    shortLabel: "豆包语音",
    defaultBaseUrl: "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async",
    allowsOptionalKey: false,
    supportsHttpTest: false,
    usesStaticPresetModels: true,
    keyPlaceholder: "API Key 或旧版 APPID:Token",
  },
  {
    id: "edge_tts",
    label: "微软 Edge 在线朗读（免密钥）",
    shortLabel: "Edge 朗读",
    defaultBaseUrl: "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
    allowsOptionalKey: true,
    keyless: true,
    supportsHttpTest: false,
    usesStaticPresetModels: true,
    keyPlaceholder: "免密钥，无需填写",
  },
  {
    id: "gpt_sovits",
    label: "GPT-SoVITS / IndexTTS（自建流式声音克隆）",
    shortLabel: "自建克隆",
    defaultBaseUrl: "http://127.0.0.1:9880",
    allowsOptionalKey: true,
    supportsHttpTest: false,
    usesStaticPresetModels: true,
    keyPlaceholder: "免密可留空；如服务端开启鉴权再填 Token",
  },
  {
    id: "deepgram",
    label: "Deepgram",
    shortLabel: "Deepgram",
    defaultBaseUrl: "wss://api.deepgram.com/v1/listen",
    allowsOptionalKey: false,
    supportsHttpTest: false,
    usesStaticPresetModels: true,
    keyPlaceholder: "输入 Deepgram API Key",
  },
  {
    id: "fish_audio",
    label: "Fish Audio 语音合成",
    shortLabel: "Fish Audio",
    defaultBaseUrl: "https://api.fish.audio",
    allowsOptionalKey: false,
    supportsHttpTest: false,
    usesStaticPresetModels: true,
    keyPlaceholder: "输入 Fish Audio API Key",
  },
  {
    id: "elevenlabs",
    label: "ElevenLabs 语音合成",
    shortLabel: "ElevenLabs",
    defaultBaseUrl: "https://api.elevenlabs.io",
    allowsOptionalKey: false,
    supportsHttpTest: false,
    usesStaticPresetModels: true,
    keyPlaceholder: "输入 ElevenLabs API Key",
  },
  {
    id: "assemblyai",
    label: "AssemblyAI 语音识别",
    shortLabel: "AssemblyAI",
    defaultBaseUrl: "wss://streaming.assemblyai.com/v3/ws",
    allowsOptionalKey: false,
    supportsHttpTest: false,
    usesStaticPresetModels: true,
    keyPlaceholder: "输入 AssemblyAI API Key",
  },
]);

export function aiProtocolInfo(id) {
  return AI_PROVIDER_PROTOCOLS.find((p) => p.id === id) || null;
}

export * from "./aiProviderPresets.js";
export * from "./aiModelCatalog.js";
export * from "./aiSlotMatching.js";
export * from "./aiProviderValidation.js";
export * from "./aiProviderApi.js";
