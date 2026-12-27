// 统一模型供应商账本（Provider Registry）静态预设、槽位定义与协议/范围基础辅助。
import {
  FALLBACK_AI_CATALOG,
  allowedProtocolsFromCatalog,
  slotAllowsFallbackFromCatalog,
} from "./aiCatalog.js";

/** 画板云端改图（RegistryRef）的新版授权缓存前缀（含 provider_id / protocol / canonical_origin / path_prefix）。 */
export const AI_EDIT_CONSENT_V2_PREFIX = "moss.draw.aiEditConsent.v2";

export function protocolSupportsHttpTest(protocol) {
  return !protocolUsesStaticModelPresets(protocol);
}

const SLOT_MODEL_PROBE_IDS = new Set([
  "draw_image",
  "draw_text",
  "laser_feedback",
  "voice_llm",
  "voice_vision",
  "voice_asr",
  "voice_tts",
  "voice_jev",
]);

/** 全部 8 个槽位都走 `POST /api/ai/slots/{slot}/test`。生图槽仍只做免费账号检查，由界面文案区分。 */
export function slotSupportsModelProbe(slotId) {
  return SLOT_MODEL_PROBE_IDS.has(slotId);
}

export function protocolUsesStaticModelPresets(protocol) {
  return (
    protocol === "doubao_ws"
    || protocol === "edge_tts"
    || protocol === "gpt_sovits"
    || protocol === "deepgram"
    || protocol === "fish_audio"
    || protocol === "elevenlabs"
    || protocol === "assemblyai"
  );
}

export function providerModelRefreshSummary(protocol, result) {
  const count = result?.discovered_count ?? 0;
  if (protocol === "typesafe" && result?.partial_refresh) {
    return `未能获取在线列表，已回退到 ${count} 个内置预设模型`;
  }
  if (protocolUsesStaticModelPresets(protocol)) return `已载入 ${count} 个内置预设模型`;
  return `已刷新 ${count} 个模型`;
}

export function protocolIsKeyless(protocol) {
  return protocol === "edge_tts";
}

/** 与后端 `moss_ai_protocol::registry::ImageApiDialect` 严格 1:1 对齐的生图方言选项。 */
export const AI_IMAGE_DIALECT_OPTIONS = Object.freeze([
  { id: "auto", label: "自动识别（推荐）" },
  { id: "images_endpoint", label: "标准 Images 接口" },
  { id: "chat_multimodal", label: "Chat 多模态出图（chat/completions）" },
  { id: "async_task", label: "异步任务轮询（百炼万相）" },
]);

export function allowedImageDialectsForProtocol(protocol) {
  switch (protocol) {
    case "gemini_native":
    case "dashscope":
      return AI_IMAGE_DIALECT_OPTIONS.filter((o) => o.id === "auto");
    case "openrouter":
    case "openai_compat":
    case "local_gateway":
      return AI_IMAGE_DIALECT_OPTIONS.filter((o) => o.id !== "async_task");
    default:
      return AI_IMAGE_DIALECT_OPTIONS.filter((o) => o.id === "auto");
  }
}

/** 与后端 `moss_ai_protocol::registry::LocalGatewayPreset` 严格 1:1 对齐的 4 项本机网关预设。 */
export const LOCAL_GATEWAY_PRESETS = Object.freeze([
  { id: "ollama", label: "Ollama", defaultBaseUrl: "http://127.0.0.1:11434/v1", defaultKeyRequirement: "optional" },
  { id: "magpie", label: "Magpie", defaultBaseUrl: "http://127.0.0.1:3425/v1", defaultKeyRequirement: "optional" },
  { id: "one_api", label: "One API / New API", defaultBaseUrl: "http://127.0.0.1:3000/v1", defaultKeyRequirement: "required" },
  { id: "custom_loopback", label: "自定义本机回环网关", defaultBaseUrl: "http://127.0.0.1:1234/v1", defaultKeyRequirement: "optional" },
]);

/** 与后端 `moss_ai_protocol::capability::ModelCapability` 严格 1:1 对齐的 8 项能力枚举。 */
export const AI_CAPABILITY_LABELS = Object.freeze({
  chat: "文本对话",
  tool_use: "工具调用",
  vision: "视觉识图",
  image_gen: "生图",
  image_edit: "改图",
  reasoning: "深度思考",
  tts: "语音合成",
  asr: "语音识别",
});

export const AI_CAPABILITY_KEYS = Object.freeze(Object.keys(AI_CAPABILITY_LABELS));

/** 百炼 `/compatible-mode/v1/models` 不返回原生图片模型时的内置置顶预设（docs/developer/api-contracts/ai-providers.md §3.2c）。 */
export const DASHSCOPE_BUILTIN_IMAGE_MODELS = Object.freeze([
  { id: "qwen-image-2.0-pro", display_name: "通义千问图像 2.0 Pro（同步生图/改图）", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null },
  { id: "qwen-image-3.0-pro", display_name: "通义千问图像 3.0 Pro（同步生图/改图）", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null },
  { id: "qwen-image-3.0", display_name: "通义千问图像 3.0（同步生图/改图）", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null },
  { id: "qwen-image-2.1-pro", display_name: "通义千问图像 2.1 Pro（同步生图/改图）", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null },
  { id: "qwen-image-plus", display_name: "通义千问图像 Plus（同步生图/改图）", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null },
  { id: "qwen-image-edit", display_name: "通义千问图像编辑（同步改图）", detected_capabilities: ["image_edit"], capability_overrides: null },
  { id: "wan2.7-image-pro", display_name: "万相 2.7 Image Pro（异步生图/改图）", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null },
  { id: "wan2.7-image", display_name: "万相 2.7 Image（异步生图/改图）", detected_capabilities: ["image_gen", "image_edit"], capability_overrides: null },
  { id: "z-image-turbo", display_name: "Z-Image Turbo（同步文生图）", detected_capabilities: ["image_gen"], capability_overrides: null },
  { id: "wan2.6-t2i", display_name: "万相 2.6 文生图（异步）", detected_capabilities: ["image_gen"], capability_overrides: null },
  { id: "wan2.5-t2i-preview", display_name: "万相 2.5 文生图（异步）", detected_capabilities: ["image_gen"], capability_overrides: null },
  { id: "wanx2.1-imageedit", display_name: "万相 2.1 图像编辑（异步改图）", detected_capabilities: ["image_edit"], capability_overrides: null },
]);

/** TypeSafe 官方直连默认模型内置候选（与后端刷新目录保持一致：仅用于决策槽位，不标对话/生图/音频能力）。 */
export const TYPESAFE_BUILTIN_JEV_MODELS = Object.freeze(
  FALLBACK_AI_CATALOG.vendors.find((vendor) => vendor.id === "typesafe").static_models.map(({ id, label }) => ({
    id, display_name: label, detected_capabilities: [], capability_overrides: null, provenance: "heuristic_rule",
  })),
);

/** OpenRouter 决策槽位内置 Jev 模型候选（与 `catalog.rs` 保持一致）。 */
export const OPENROUTER_BUILTIN_JEV_MODELS = Object.freeze([
  { id: "typesafe/jev-1.14", display_name: "OpenRouter · Jev 1.14（决策槽位）", detected_capabilities: [], capability_overrides: null, provenance: "heuristic_rule" },
  { id: "typesafe/jev-1.13", display_name: "OpenRouter · Jev 1.13（决策槽位）", detected_capabilities: [], capability_overrides: null, provenance: "heuristic_rule" },
]);

/** 百炼原生语音合成内置模型候选（`/compatible-mode/v1/models` 不返回原生 TTS 模型时的补齐预设，与 `catalog.rs` 保持一致）。 */
export const DASHSCOPE_BUILTIN_TTS_MODELS = Object.freeze([
  { id: "qwen-audio-3.1-tts-flash", display_name: "Qwen-Audio 3.1 TTS Flash（流式合成/声音克隆）", detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" },
  { id: "qwen-audio-3.1-tts-plus", display_name: "Qwen-Audio 3.1 TTS Plus（高表现力/声音克隆）", detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" },
  { id: "qwen-audio-3.0-tts-flash", display_name: "Qwen-Audio 3.0 TTS Flash（声音克隆）", detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" },
  { id: "qwen-audio-3.0-tts-plus", display_name: "Qwen-Audio 3.0 TTS Plus（声音克隆）", detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" },
  { id: "cosyvoice-v3.5-flash", display_name: "CosyVoice v3.5 Flash（声音克隆）", detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" },
  { id: "cosyvoice-v3.5-plus", display_name: "CosyVoice v3.5 Plus（声音克隆）", detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" },
  { id: "qwen3-tts-flash", display_name: "Qwen3-TTS Flash（系统音色）", detected_capabilities: ["tts"], capability_overrides: null, provenance: "heuristic_rule" },
]);

/** 3 类语音专用协议内置静态模型预设（与 `catalog.rs` 保持一致，免发网即可直接挑选绑定）。 */
export const DOUBAO_BUILTIN_ASR_MODELS = Object.freeze([
  { id: "volc.bigasr.sauc.duration", display_name: "豆包流式识别 1.0 · 小时版", detected_capabilities: ["asr"], capability_overrides: null },
  { id: "volc.bigasr.sauc.concurrent", display_name: "豆包流式识别 1.0 · 并发版", detected_capabilities: ["asr"], capability_overrides: null },
  { id: "volc.seedasr.sauc.duration", display_name: "豆包流式识别 2.0 · 小时版", detected_capabilities: ["asr"], capability_overrides: null },
  { id: "volc.seedasr.sauc.concurrent", display_name: "豆包流式识别 2.0 · 并发版", detected_capabilities: ["asr"], capability_overrides: null },
]);

export const DOUBAO_BUILTIN_TTS_MODELS = Object.freeze([
  { id: "seed-tts-2.0", display_name: "豆包语音合成 2.0", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "seed-tts-1.0", display_name: "豆包语音合成 1.0", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "volc.service_type.10029", display_name: "豆包大模型语音合成 · 并发版", detected_capabilities: ["tts"], capability_overrides: null },
]);

export const EDGE_TTS_BUILTIN_MODELS = Object.freeze([
  { id: "edge-tts", display_name: "微软 Edge 在线朗读（免密钥）", detected_capabilities: ["tts"], capability_overrides: null },
]);

export const DEEPGRAM_BUILTIN_ASR_MODELS = Object.freeze([
  { id: "nova-2", display_name: "Nova-2（中文流式识别）", detected_capabilities: ["asr"], capability_overrides: null },
  { id: "nova-3", display_name: "Nova-3（中文流式识别，支持热词）", detected_capabilities: ["asr"], capability_overrides: null },
]);

export const DEEPGRAM_BUILTIN_TTS_MODELS = Object.freeze([
  { id: "aura-2-thalia-en", display_name: "Aura-2 Thalia（英文朗读 · 女声）", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "aura-2-andromeda-en", display_name: "Aura-2 Andromeda（英文朗读 · 女声）", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "aura-2-helena-en", display_name: "Aura-2 Helena（英文朗读 · 女声）", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "aura-2-apollo-en", display_name: "Aura-2 Apollo（英文朗读 · 男声）", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "aura-2-arcas-en", display_name: "Aura-2 Arcas（英文朗读 · 男声）", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "aura-asteria-en", display_name: "Aura-1 Asteria（英文朗读 · 女声）", detected_capabilities: ["tts"], capability_overrides: null },
]);

export const ELEVENLABS_BUILTIN_MODELS = Object.freeze([
  { id: "eleven_multilingual_v2", display_name: "Multilingual v2（多语言，含中文）", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "eleven_flash_v2_5", display_name: "Flash v2.5（低延迟，含中文）", detected_capabilities: ["tts"], capability_overrides: null },
]);

export const ASSEMBLYAI_BUILTIN_MODELS = Object.freeze([
  { id: "assemblyai-stt-3-7-realtime-agent", display_name: "STT 3.7 Realtime Agent（中文流式识别，推荐）", detected_capabilities: ["asr"], capability_overrides: null },
  { id: "assemblyai-stt-3-7-realtime", display_name: "STT 3.7 Realtime（中文流式识别）", detected_capabilities: ["asr"], capability_overrides: null },
  { id: "universal-3-6-pro", display_name: "Universal 3.6 Pro（中文流式识别）", detected_capabilities: ["asr"], capability_overrides: null },
]);

export const FISH_AUDIO_BUILTIN_MODELS = Object.freeze([
  { id: "s3-pro-free", display_name: "S3 Pro 免费版", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "s3-pro", display_name: "S3 Pro（付费）", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "s2.1-pro-free", display_name: "S2.1 Pro 免费版", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "s2.1-pro", display_name: "S2.1 Pro（付费）", detected_capabilities: ["tts"], capability_overrides: null },
]);

export const GPT_SOVITS_BUILTIN_MODELS = Object.freeze([
  { id: "gpt-sovits", display_name: "GPT-SoVITS api_v2.py（自建流式克隆）", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "indextts", display_name: "IndexTTS / IndexTTS2（自建流式克隆）", detected_capabilities: ["tts"], capability_overrides: null },
]);

/** 全部 8 个业务用途槽位定义（Phase 4：画板 2 槽 + 激光反馈 1 槽 + 语音 5 槽全部开放；仅 `draw_text` 与 `voice_llm` 允许单层备用）。 */
export const AI_SLOT_DEFS = Object.freeze([
  {
    id: "draw_image",
    group: "draw",
    label: "画板生图 / 改图",
    hint: "创作画板位图生图、剪影与语义重绘",
    requiredCap: "image_gen",
    supportsEditModel: true,
    supportsFallback: false,
    supportsVoiceExtras: false,
    phaseLocked: false,
  },
  {
    id: "draw_text",
    group: "draw",
    label: "画板文本与微调",
    hint: "几何标牌 SVG 生成与一句话指令解析",
    requiredCap: "chat",
    supportsEditModel: false,
    supportsFallback: true,
    supportsVoiceExtras: false,
    phaseLocked: false,
  },
  {
    id: "laser_feedback",
    group: "laser",
    label: "激光反馈分析",
    hint: "成品质量评估与调参建议（支持 OpenRouter、TypeSafe 直连或本机网关）",
    requiredCap: "chat",
    supportsEditModel: false,
    supportsFallback: false,
    supportsVoiceExtras: false,
    phaseLocked: false,
  },
  {
    id: "voice_llm",
    group: "voice",
    label: "语音对话模型",
    hint: "小智对话主模型（已开本地模型时优先用本地）",
    requiredCap: "chat",
    supportsEditModel: false,
    supportsFallback: true,
    supportsVoiceExtras: false,
    phaseLocked: false,
  },
  {
    id: "voice_vision",
    group: "voice",
    label: "语音视觉模型",
    hint: "小智拍照识图（本地视觉优先，仍受视觉总开关控制）",
    requiredCap: "vision",
    supportsEditModel: false,
    supportsFallback: false,
    supportsVoiceExtras: false,
    phaseLocked: false,
  },
  {
    id: "voice_tts",
    group: "voice",
    label: "语音合成 TTS",
    hint: "语音播报（百炼 / 豆包 / Edge / 自建克隆 / OpenAI 兼容 / 本机网关，本地优先）",
    requiredCap: "tts",
    supportsEditModel: false,
    supportsFallback: false,
    supportsVoiceExtras: true,
    phaseLocked: false,
  },
  {
    id: "voice_asr",
    group: "voice",
    label: "语音识别 ASR",
    hint: "语音转文字（豆包 / OpenAI 兼容 / 本机网关，本地优先）",
    requiredCap: "asr",
    supportsEditModel: false,
    supportsFallback: false,
    supportsVoiceExtras: false,
    phaseLocked: false,
  },
  {
    id: "voice_jev",
    group: "voice",
    label: "语音前置筛选",
    hint: "对话前轻量筛选与续听（本地模型优先）",
    requiredCap: "chat",
    supportsEditModel: false,
    supportsFallback: false,
    supportsVoiceExtras: false,
    phaseLocked: false,
  },
]);

/** 与后端 `set_slot_binding` 严格对齐的槽位协议白名单（传入 `catalog` 时优先采用服务端目录，不传时沿用静态回退表）。 */
export function allowedProtocolsForSlot(slotId, catalog = null) {
  if (Array.isArray(catalog?.slots)) {
    return allowedProtocolsFromCatalog(catalog, slotId);
  }
  switch (slotId) {
    case "laser_feedback":
    case "voice_jev":
      return ["openrouter", "typesafe", "local_gateway"];
    case "voice_tts":
      return ["dashscope", "openai_compat", "local_gateway", "doubao_ws", "edge_tts", "gpt_sovits", "fish_audio", "deepgram", "elevenlabs"];
    case "voice_asr":
      return ["openai_compat", "local_gateway", "doubao_ws", "deepgram", "assemblyai"];
    case "voice_llm":
    case "voice_vision":
      return ["openrouter", "dashscope", "openai_compat", "local_gateway"];
    case "draw_image":
    case "draw_text":
      return ["openrouter", "dashscope", "openai_compat", "gemini_native", "local_gateway"];
    default:
      return [];
  }
}

/** 判断指定槽位是否允许配置单层备用模型（传入 `catalog` 时优先采用服务端目录，不传时沿用静态回退表）。 */
export function slotAllowsFallback(slotId, catalog = null) {
  if (Array.isArray(catalog?.slots)) {
    return slotAllowsFallbackFromCatalog(catalog, slotId);
  }
  const found = AI_SLOT_DEFS.find((d) => d.id === slotId);
  return Boolean(found?.supportsFallback);
}

export function isProviderAllowedForSlot(slotId, provider, catalog = null) {
  if (!provider?.protocol) return false;
  return allowedProtocolsForSlot(slotId, catalog).includes(provider.protocol);
}

/** 主槽为本机网关而备用槽为云端协议时，须显式勾选出网确认（防本机隐私数据静默外泄）。 */
export function sameBindingScope(a, b) {
  return a.protocol === b.protocol
    && a.canonical_origin === b.canonical_origin
    && a.approved_service_path_prefix === b.approved_service_path_prefix;
}

/** 供应商地址改过后，后端按旧地址范围拒绝调用，要用户重新确认一次。 */
export function bindingScopeStale(ref, provider) {
  return Boolean(
    provider?.binding_scope
      && ref?.expected_binding_scope
      && !sameBindingScope(provider.binding_scope, ref.expected_binding_scope),
  );
}

export function isFallbackCloudEgress(primaryProvider, fallbackProvider) {
  return Boolean(
    primaryProvider?.protocol === "local_gateway"
      && fallbackProvider?.protocol
      && fallbackProvider.protocol !== "local_gateway",
  );
}

export const READINESS_LABELS = Object.freeze({
  ready: "已就绪",
  unconfigured: "未配置",
  disabled: "已停用",
  invalid: "配置失效",
});

export function localGatewayPresetInfo(id) {
  return LOCAL_GATEWAY_PRESETS.find((p) => p.id === id) || null;
}

/** 严格按扁平 `item.id` 查找供应商（对齐 Rust `#[serde(flatten)] RegistryProviderView`）；找不到返回 null，绝不静默默认第一项。 */
export function selectProviderById(providers, providerId) {
  if (!providerId || !Array.isArray(providers)) return null;
  return providers.find((item) => item && item.id === providerId) || null;
}

/** 返回槽位对应的单项目标能力（Jev 决策槽位返回 `"jev"`；`draw_image` 在 `forEdit=true` 时返回 `"image_edit"`）。 */
export function slotRequiredCapability(slotId, { forEdit = false } = {}) {
  switch (slotId) {
    case "draw_image":
      return forEdit ? "image_edit" : "image_gen";
    case "draw_edit":
      return "image_edit";
    case "draw_text":
    case "voice_llm":
      return "chat";
    case "voice_vision":
      return "vision";
    case "voice_tts":
      return "tts";
    case "voice_asr":
      return "asr";
    case "voice_jev":
    case "laser_feedback":
      return "jev";
    default:
      return "";
  }
}

/** 获取用途槽位对用户友好的中文名称。 */
export function slotDisplayName(slotId) {
  if (slotId === "draw_edit") return "画板改图";
  const found = AI_SLOT_DEFS.find((d) => d.id === slotId);
  return found ? found.label : String(slotId || "");
}

/** 返回某个供应商当前正在被哪些业务槽位（含单层备用）使用。 */
export function providerUsedSlots(snapshot, providerId) {
  if (!providerId || !snapshot?.slots || typeof snapshot.slots !== "object") return [];
  const used = [];
  for (const def of AI_SLOT_DEFS) {
    const binding = snapshot.slots[def.id];
    if (!binding || binding.mode !== "registry_ref") continue;
    if (binding.provider_id === providerId) {
      used.push({ slotId: def.id, label: def.label, isFallback: false });
    }
    if (binding.fallback?.provider_id === providerId) {
      used.push({ slotId: def.id, label: `${def.label}（备用）`, isFallback: true });
    }
  }
  return used;
}
