// 统一模型供应商账本（Provider Registry）前端协议元数据、纯逻辑校验与单项 API 客户端（PR-06）。
import { deleteJson, getJson, postJson, putJson } from "./api/client.js";
import { allowedProtocolsFromCatalog, slotAllowsFallbackFromCatalog } from "./aiCatalog.js";

/** 画板云端改图（RegistryRef）的新版授权缓存前缀（含 provider_id / protocol / canonical_origin / path_prefix）。 */
export const AI_EDIT_CONSENT_V2_PREFIX = "moss.draw.aiEditConsent.v2";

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
    usesStaticPresetModels: true,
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
]);

export function protocolSupportsHttpTest(protocol) {
  return protocol !== "doubao_ws" && protocol !== "edge_tts" && protocol !== "gpt_sovits";
}

export function protocolUsesStaticModelPresets(protocol) {
  return (
    protocol === "typesafe"
    || protocol === "doubao_ws"
    || protocol === "edge_tts"
    || protocol === "gpt_sovits"
  );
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

/** 百炼 `/compatible-mode/v1/models` 不返回原生图片模型时的内置置顶预设（规划 §3.2）。 */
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
export const TYPESAFE_BUILTIN_JEV_MODELS = Object.freeze([
  { id: "jev-latest", display_name: "TypeSafe Jev（仅决策槽位）", detected_capabilities: [], capability_overrides: null },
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

export const GPT_SOVITS_BUILTIN_MODELS = Object.freeze([
  { id: "gpt-sovits", display_name: "GPT-SoVITS api_v2.py（自建流式克隆）", detected_capabilities: ["tts"], capability_overrides: null },
  { id: "indextts", display_name: "IndexTTS / IndexTTS2（自建流式克隆）", detected_capabilities: ["tts"], capability_overrides: null },
]);

/** 功能分组（用于把 8 个分配项按用户场景清爽归类）。 */
export const AI_SLOT_GROUPS = Object.freeze([
  { id: "draw", label: "画板" },
  { id: "laser", label: "激光调参" },
  { id: "voice", label: "小智语音" },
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
      return ["dashscope", "openai_compat", "local_gateway", "doubao_ws", "edge_tts", "gpt_sovits"];
    case "voice_asr":
      return ["openai_compat", "local_gateway", "doubao_ws"];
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

function isAlibabaPaygHostname(hostname) {
  const lower = String(hostname || "").toLowerCase();
  if (!lower || lower.startsWith("token-plan.")) return false;
  return (
    lower === "dashscope.aliyuncs.com"
    || lower === "dashscope-intl.aliyuncs.com"
    || lower === "qianwenaiapi.com"
    || lower.endsWith(".qianwenaiapi.com")
    || lower === "qwencloudapi.com"
    || lower.endsWith(".qwencloudapi.com")
    || lower === "maas.aliyuncs.com"
    || lower.endsWith(".maas.aliyuncs.com")
  );
}

/** 规范化阿里云百炼账号基础地址（剥离兼容层或单接口后缀，保留专属工作空间主机与自定义路径前缀）。 */
export function normalizeDashscopeProviderBaseUrl(rawUrl) {
  const trimmed = String(rawUrl || "").trim().replace(/\/+$/, "");
  if (!trimmed || !/^https?:\/\//i.test(trimmed)) return "https://dashscope.aliyuncs.com";
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    return trimmed;
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash || !parsed.hostname) {
    return trimmed;
  }
  let path = parsed.pathname.replace(/\/+$/, "");
  for (const opSuffix of [
    "/services/audio/tts/SpeechSynthesizer",
    "/services/audio/tts/speechsynthesizer",
    "/services/audio/tts/customization",
    "/services/aigc/multimodal-generation/generation",
    "/services/aigc/image-generation/generation",
    "/services/aigc/text2image/image-synthesis",
    "/services/aigc/image2image/image-synthesis",
    "/chat/completions",
    "/audio/transcriptions",
    "/audio/speech",
    "/models",
  ]) {
    if (path.endsWith(opSuffix)) {
      path = path.slice(0, -opSuffix.length).replace(/\/+$/, "");
      break;
    }
  }
  for (const verSuffix of ["/compatible-mode/v1", "/api/v1", "/v1"]) {
    if (path.endsWith(verSuffix)) {
      path = path.slice(0, -verSuffix.length).replace(/\/+$/, "");
      break;
    }
  }
  return `${parsed.origin}${path}`;
}

/**
 * 当用户在账号草稿中选择 `openai_compat` 但输入了阿里云百炼按量域名（排除 `token-plan.*`）时，
 * 返回非阻断引导文案与一键切换后的规范化 `dashscope` 地址。
 */
export function suggestDashscopeProtocolForDraft(draft) {
  if (!draft || draft.protocol !== "openai_compat") return null;
  const raw = String(draft.base_url || "").trim();
  if (!raw || !/^https?:\/\//i.test(raw) || /[<>\s]/.test(raw)) return null;
  try {
    const parsed = new URL(raw);
    if (parsed.username || parsed.password || !isAlibabaPaygHostname(parsed.hostname)) return null;
    return {
      suggestedProtocol: "dashscope",
      suggestedBaseUrl: normalizeDashscopeProviderBaseUrl(raw),
      message: "检测到阿里云百炼地址：当前选为「OpenAI 兼容中转」，画板生图/改图与百炼语音合成将无法使用。",
      actionLabel: "切换为阿里云百炼协议",
    };
  } catch {
    return null;
  }
}

export function isProviderAllowedForSlot(slotId, provider, catalog = null) {
  if (!provider?.protocol) return false;
  return allowedProtocolsForSlot(slotId, catalog).includes(provider.protocol);
}

/** 主槽为本机网关而备用槽为云端协议时，须显式勾选出网确认（防本机隐私数据静默外泄）。 */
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

export function aiProtocolInfo(id) {
  return AI_PROVIDER_PROTOCOLS.find((p) => p.id === id) || null;
}

export function localGatewayPresetInfo(id) {
  return LOCAL_GATEWAY_PRESETS.find((p) => p.id === id) || null;
}

export function aiProviderErrorCode(res) {
  const code = res?.data?.detail?.error_code;
  return typeof code === "string" ? code : "";
}

export function aiProviderErrorMessage(res) {
  const data = res?.data || {};
  if (typeof data.result === "string" && data.result) return data.result;
  return res?.status ? `HTTP ${res.status}` : "请求失败";
}

export function isRegistryConflict(res) {
  return res?.status === 409 && aiProviderErrorCode(res) === "registry_revision_conflict";
}

export function isImportSnapshotChanged(res) {
  return res?.status === 409 && aiProviderErrorCode(res) === "import_snapshot_changed";
}

export function isDrawAiTargetChanged(res) {
  return res?.status === 409 && aiProviderErrorCode(res) === "draw_ai_target_changed";
}

/** 严格按扁平 `item.id` 查找供应商（对齐 Rust `#[serde(flatten)] RegistryProviderView`）；找不到返回 null，绝不静默默认第一项。 */
export function selectProviderById(providers, providerId) {
  if (!providerId || !Array.isArray(providers)) return null;
  return providers.find((item) => item && item.id === providerId) || null;
}

/** 计算模型最终有效能力列表（与 Rust `ProviderModelEntry::effective_capabilities` 一致：`capability_overrides` 为整表替换数组）。 */
export function effectiveModelCapabilities(model) {
  if (Array.isArray(model?.capability_overrides)) {
    return [...model.capability_overrides];
  }
  return Array.isArray(model?.detected_capabilities) ? [...model.detected_capabilities] : [];
}

/**
 * 按槽位用途与有效能力对模型候选排序并标注提示（规划 §3.2）：
 * - `draw_image`（生图）：置顶 `image_gen`（兼含 `image_edit` 标「可改图」），百炼协议合并内置原生生图模型预设；
 * - `draw_image`（改图覆写 `forEdit=true`）：置顶 `image_edit`；
 * - `draw_text` / `laser_feedback`：置顶非 `reasoning` 的轻量 `chat` 模型，其次 `reasoning` 模型，其余靠后。
 */
export function rankSlotModelCandidates(slotId, provider, { forEdit = false } = {}) {
  const baseModels = Array.isArray(provider?.models) ? provider.models : [];
  const merged = [];
  const seen = new Set();
  const dashscopeImagePresets = slotId === "draw_image" && provider?.protocol === "dashscope"
    ? new Map(DASHSCOPE_BUILTIN_IMAGE_MODELS.map((p) => [p.id, p]))
    : null;

  for (const m of baseModels) {
    if (m?.id && !seen.has(m.id)) {
      seen.add(m.id);
      const preset = dashscopeImagePresets?.get(m.id);
      // 远端列表未手工覆写能力时，补齐内置预设已标注的能力（如 image_edit / image_gen），保留手工 capability_overrides 优先
      if (preset && !Array.isArray(m.capability_overrides)) {
        const baseCaps = Array.isArray(m.detected_capabilities) ? m.detected_capabilities : [];
        const mergedCaps = [...new Set([...baseCaps, ...preset.detected_capabilities])];
        merged.push({
          ...m,
          display_name: m.display_name || preset.display_name,
          detected_capabilities: mergedCaps,
        });
      } else {
        merged.push(m);
      }
    }
  }
  if (dashscopeImagePresets) {
    for (const preset of DASHSCOPE_BUILTIN_IMAGE_MODELS) {
      if (!seen.has(preset.id)) {
        seen.add(preset.id);
        merged.push(preset);
      }
    }
  }
  if ((slotId === "laser_feedback" || slotId === "voice_jev") && provider?.protocol === "typesafe") {
    for (const preset of TYPESAFE_BUILTIN_JEV_MODELS) {
      if (!seen.has(preset.id)) {
        seen.add(preset.id);
        merged.push(preset);
      }
    }
  }
  if (slotId === "voice_asr" && provider?.protocol === "doubao_ws") {
    for (const preset of DOUBAO_BUILTIN_ASR_MODELS) {
      if (!seen.has(preset.id)) {
        seen.add(preset.id);
        merged.push(preset);
      }
    }
  }
  if (slotId === "voice_tts") {
    const voicePresets =
      provider?.protocol === "doubao_ws"
        ? DOUBAO_BUILTIN_TTS_MODELS
        : provider?.protocol === "edge_tts"
          ? EDGE_TTS_BUILTIN_MODELS
          : provider?.protocol === "gpt_sovits"
            ? GPT_SOVITS_BUILTIN_MODELS
            : [];
    for (const preset of voicePresets) {
      if (!seen.has(preset.id)) {
        seen.add(preset.id);
        merged.push(preset);
      }
    }
  }

  // 豆包同一账号同时涵盖 ASR 与 TTS 资源 ID，在对应槽位过滤掉仅声明另一方向的静态条目以免误选
  const filteredMerged = provider?.protocol === "doubao_ws" && (slotId === "voice_asr" || slotId === "voice_tts")
    ? merged.filter((m) => {
      const caps = effectiveModelCapabilities(m);
      if (caps.length === 0) return true;
      return slotId === "voice_asr" ? caps.includes("asr") : caps.includes("tts");
    })
    : merged;

  const score = (model) => {
    const caps = new Set(effectiveModelCapabilities(model));
    if (slotId === "draw_image") {
      if (forEdit) {
        if (caps.has("image_edit")) return 0;
        if (caps.has("image_gen")) return 1;
        return 2;
      }
      if (caps.has("image_gen") && caps.has("image_edit")) return 0;
      if (caps.has("image_gen")) return 1;
      if (caps.has("image_edit")) return 2;
      return 3;
    }
    if (slotId === "voice_vision") {
      if (caps.has("vision")) return 0;
      if (caps.has("chat")) return 1;
      return 2;
    }
    if (slotId === "voice_tts") {
      if (caps.has("tts")) return 0;
      return 1;
    }
    if (slotId === "voice_asr") {
      if (caps.has("asr")) return 0;
      return 1;
    }
    if (caps.has("chat") && !caps.has("reasoning")) return 0;
    if (caps.has("chat")) return 1;
    if (caps.has("reasoning")) return 2;
    return 3;
  };

  return filteredMerged
    .map((model, idx) => {
      const caps = new Set(effectiveModelCapabilities(model));
      const tags = [];
      if (slotId === "draw_image") {
        if (caps.has("image_edit")) tags.push("可改图");
        else if (caps.has("image_gen")) tags.push("生图");
      } else if (slotId === "voice_vision") {
        if (caps.has("vision")) tags.push("视觉识图");
      } else if (slotId === "voice_tts") {
        if (caps.has("tts")) tags.push("语音合成");
      } else if (slotId === "voice_asr") {
        if (caps.has("asr")) tags.push("语音识别");
      } else if (caps.has("reasoning")) {
        tags.push("深度思考·可能较慢");
      } else if (caps.has("chat")) {
        tags.push("推荐文本");
      }
      const baseLabel = model.display_name || model.id;
      const label = tags.length ? `${baseLabel}（${tags.join(" / ")}）` : baseLabel;
      return { id: model.id, label, score: score(model), idx };
    })
    .sort((a, b) => (a.score - b.score) || (a.idx - b.idx))
    .map(({ id, label }) => ({ id, label }));
}

/** 判断指定槽位所选模型是否为深度思考/推理模型（用于 `draw_text` 15 秒超时风险提醒）。 */
export function isReasoningModelSelected(provider, modelId) {
  const id = String(modelId || "").trim();
  if (!id) return false;
  const models = Array.isArray(provider?.models) ? provider.models : [];
  const found = models.find((m) => m?.id === id);
  if (found) {
    return effectiveModelCapabilities(found).includes("reasoning");
  }
  const lower = id.toLowerCase();
  return /(?:^|[-_/:])(r1|qwq|o1|o3|o4-mini|thinking|reasoner)(?:$|[-_/:.])/.test(lower);
}

export function formatScopeDisplay(scope) {
  if (!scope || typeof scope !== "object") return "";
  const origin = String(scope.canonical_origin || "");
  const prefix = String(scope.approved_service_path_prefix || "");
  return `${origin}${prefix}`;
}

/**
 * 判断编辑供应商表单时是否修改了协议、源站或路径前缀（近似前端提示，最终权威判定仍由后端单事务范围围栏兜底）。
 */
export function providerScopeMayHaveChanged(savedProvider, draft) {
  if (!savedProvider || !draft) return false;
  if (savedProvider.protocol !== draft.protocol) return true;
  const savedUrl = String(savedProvider.base_url || "").trim().replace(/\/+$/, "");
  const draftUrl = String(draft.base_url || "").trim().replace(/\/+$/, "");
  return savedUrl !== draftUrl;
}

/**
 * 构造 RegistryRef 画板云端改图的本地授权缓存键：
 * `moss.draw.aiEditConsent.v2:<provider_id>:<protocol>:<canonical_origin>:<approved_service_path_prefix>`
 */
export function buildRegistryEditConsentKey(channel) {
  if (!channel || channel.binding_mode !== "registry_ref" || !channel.binding_scope) return "";
  const providerId = String(channel.provider_id || "");
  const protocol = String(channel.protocol || channel.binding_scope.protocol || "");
  const origin = String(channel.binding_scope.canonical_origin || "");
  const prefix = String(channel.binding_scope.approved_service_path_prefix || "");
  if (!providerId || !protocol || !origin) return "";
  return `${AI_EDIT_CONSENT_V2_PREFIX}:${providerId}:${protocol}:${origin}:${prefix}`;
}

/**
 * 从 `/api/draw/ai-settings` 状态构造 `POST /api/draw/ai-edit` 必填的 `expected_target`（仅 RegistryRef 模式）。
 */
export function buildExpectedEditTarget(status) {
  const ch = status?.draw_edit;
  if (!ch || ch.binding_mode !== "registry_ref" || !ch.provider_id || !ch.protocol || !ch.binding_scope) {
    return null;
  }
  const rev = Number(status?.registry_revision);
  if (!Number.isInteger(rev) || rev < 0) return null;
  return {
    provider_id: ch.provider_id,
    protocol: ch.protocol,
    binding_scope: {
      protocol: ch.binding_scope.protocol,
      canonical_origin: ch.binding_scope.canonical_origin,
      approved_service_path_prefix: ch.binding_scope.approved_service_path_prefix || "",
    },
    registry_revision: rev,
  };
}

export function generateIdempotencyKey() {
  const rand = typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
    ? crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  return `imp-${rand}`;
}

export function generateDrawAiRequestId() {
  const rand = typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
    ? crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;
  return `req-${rand}`;
}

export function cancelDrawAiRequest(requestId, options) {
  const id = String(requestId || "").trim();
  if (!id) return Promise.resolve({ ok: false, status: 400, data: { success: false, result: "缺少 request_id" } });
  return postJson("/api/draw/ai-cancel", { request_id: id }, { timeoutMs: 5_000, ...options });
}

// ── 单项 / 增量 API 客户端 ──────────────────────────────────────────────────

function normalizeProviderMutationBody(body) {
  if (!body || typeof body !== "object") return {};
  const payload = { ...body };
  if (Object.prototype.hasOwnProperty.call(payload, "vendor_id")) {
    const vid = typeof payload.vendor_id === "string" ? payload.vendor_id.trim() : payload.vendor_id;
    if (vid === "" || vid === undefined) {
      delete payload.vendor_id;
    } else {
      payload.vendor_id = vid;
    }
  }
  if (Object.prototype.hasOwnProperty.call(payload, "region_id")) {
    const rid = typeof payload.region_id === "string" ? payload.region_id.trim() : payload.region_id;
    if (!payload.vendor_id || rid === "" || rid === undefined) {
      delete payload.region_id;
    } else {
      payload.region_id = rid;
    }
  }
  return payload;
}

export function fetchAiProviders(options) {
  return getJson("/api/ai/providers", { timeoutMs: 15_000, ...options });
}

export function createAiProvider(body, options) {
  return postJson("/api/ai/providers", normalizeProviderMutationBody(body), { timeoutMs: 15_000, ...options });
}

export function updateAiProvider(providerId, body, options) {
  return putJson(
    `/api/ai/providers/${encodeURIComponent(providerId)}`,
    normalizeProviderMutationBody(body),
    { timeoutMs: 15_000, ...options },
  );
}

export function deleteAiProvider(providerId, expectedRegistryRevision, options) {
  return deleteJson(
    `/api/ai/providers/${encodeURIComponent(providerId)}`,
    { expected_registry_revision: expectedRegistryRevision },
    { timeoutMs: 15_000, ...options },
  );
}

export function testAiProvider(body, options) {
  return postJson("/api/ai/providers/test", body, { timeoutMs: 20_000, ...options });
}

export function refreshAiProviderModels(providerId, options) {
  return postJson(`/api/ai/providers/${encodeURIComponent(providerId)}/models/refresh`, {}, { timeoutMs: 25_000, ...options });
}

export function upsertAiProviderModel(providerId, modelId, body, options) {
  return putJson(
    `/api/ai/providers/${encodeURIComponent(providerId)}/models/${encodeURIComponent(modelId)}`,
    body,
    { timeoutMs: 15_000, ...options },
  );
}

export function deleteAiProviderModel(providerId, modelId, expectedRegistryRevision, options) {
  return deleteJson(
    `/api/ai/providers/${encodeURIComponent(providerId)}/models/${encodeURIComponent(modelId)}`,
    { expected_registry_revision: expectedRegistryRevision },
    { timeoutMs: 15_000, ...options },
  );
}

export function setAiSlotBinding(slotKind, binding, expectedRegistryRevision, options) {
  return putJson(
    `/api/ai/slots/${encodeURIComponent(slotKind)}`,
    { binding, expected_registry_revision: expectedRegistryRevision },
    { timeoutMs: 15_000, ...options },
  );
}

export function previewLegacyImport(options) {
  return postJson("/api/ai/providers/import-legacy", { dry_run: true }, { timeoutMs: 15_000, ...options });
}

export function commitLegacyImport({ previewToken, idempotencyKey, selectedCandidateIds, expectedRegistryRevision }, options) {
  return postJson(
    "/api/ai/providers/import-legacy",
    {
      dry_run: false,
      preview_token: previewToken,
      import_idempotency_key: idempotencyKey,
      selected_candidate_ids: selectedCandidateIds,
      expected_registry_revision: expectedRegistryRevision,
    },
    { timeoutMs: 15_000, ...options },
  );
}

export function cleanupLegacySecrets({ secretNames, expectedRegistryRevision }, options) {
  return postJson(
    "/api/ai/providers/cleanup-legacy",
    {
      secret_names: secretNames,
      expected_registry_revision: expectedRegistryRevision,
    },
    { timeoutMs: 15_000, ...options },
  );
}
