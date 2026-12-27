// InlineSlotConfigurator 共享纯辅助函数（筛选文案、能力标签、探测负载、焦点与顶层浮层判断）。
import { OPEN_MENU_ATTR } from "../../../ui/useMenuEscape.js";
import {
  AI_CAPABILITY_LABELS,
  AI_SLOT_DEFS,
  effectiveModelCapabilities,
  isJevModelId,
  slotDisplayName,
  slotModelMatch,
} from "../aiProviders.js";
import { isDashscopeMultimodalTtsModel } from "../../voice/voiceState.js";

export const VENDOR_SEARCH_ALIASES = Object.freeze({
  dashscope: "aliyun bailian qwen tongyi 阿里云 百炼 通义 千问",
  openrouter: "or router 海外 聚合",
  openai: "gpt chatgpt whisper",
  gemini: "google 谷歌",
  deepseek: "ds 深度求索",
  moonshot: "kimi 月之暗面",
  zhipu: "glm bigmodel 智谱",
  minimax: "海螺",
  volcengine: "ark doubao 火山 方舟 字节",
  xai: "grok",
  groq: "lpu",
  siliconflow: "硅基流动",
  typesafe: "jev 决策 官方直连",
  doubao: "volc openspeech 火山 豆包 语音",
  edge_tts: "microsoft 微软 免费 朗读",
  deepgram: "asr tts nova aura 海外 识别 英文 朗读",
  fish_audio: "fishaudio tts 海外 朗读 合成",
  elevenlabs: "eleven labs 11labs tts 海外 朗读 合成",
  assemblyai: "assembly ai asr stt 海外 识别",
  gpt_sovits: "indextts 克隆 自建",
  ollama: "local 本机 本地",
  magpie: "local 本机 聚合 网关",
  one_api: "new api local 本机 网关",
  custom_loopback: "lmstudio vllm local 本机 回环 网关",
  custom_openai_compat: "custom relay proxy 自定义 中转 兼容",
});

export const NO_LOCAL_SOURCES = Object.freeze([]);
export const LIST_VIEW = Object.freeze({ kind: "list" });

export const EMPTY_DRAFT = Object.freeze({
  dirty: false,
  providerId: "",
  providerName: "",
  modelId: "",
  label: "",
});

/** 只接受浏览器可直接播放的音频 data URL，拒绝 http(s) 与脚本地址。 */
export const PREVIEW_AUDIO_DATA_URL = /^data:audio\/[a-z0-9.+-]+;base64,/;

export function capabilityActionLabel(cap) {
  switch (cap) {
    case "chat":
      return "对话";
    case "tool_use":
      return "工具调用";
    case "vision":
      return "识图";
    case "image_gen":
      return "生图";
    case "image_edit":
      return "改图";
    case "reasoning":
      return "深度思考";
    case "tts":
      return "语音合成";
    case "asr":
      return "语音识别";
    case "jev":
      return "决策筛选";
    default:
      return AI_CAPABILITY_LABELS[cap] || cap;
  }
}

export function slotCapListLabel(slotId, requiredCapLabel) {
  if (slotId === "voice_jev") return "能做前置筛选的模型";
  if (slotId === "laser_feedback") return "能做决策筛选的模型";
  return `能做${requiredCapLabel}的模型`;
}

export function slotServiceNoun(slotId) {
  switch (slotId) {
    case "voice_asr":
      return "语音识别";
    case "voice_tts":
      return "语音合成";
    case "voice_llm":
      return "语音对话";
    case "voice_vision":
      return "语音识图";
    case "voice_jev":
      return "语音前置筛选";
    case "laser_feedback":
      return "激光反馈分析";
    case "draw_image":
      return "画板生图";
    case "draw_text":
      return "画板文本";
    default:
      return slotDisplayName(slotId);
  }
}

/** 列表里只显示域名（含端口），完整地址在第二层。 */
export function addressHost(baseUrl) {
  return String(baseUrl || "").replace(/^\w+:\/\//, "").split("/")[0];
}

export function isElementVisible(el) {
  if (!el || !el.isConnected) return false;
  if (el.closest?.('[hidden], [aria-hidden="true"], [inert]')) return false;
  if (typeof window !== "undefined" && typeof window.getComputedStyle === "function") {
    let cur = el;
    while (cur && cur.nodeType === 1) {
      const style = window.getComputedStyle(cur);
      if (style.display === "none" || style.visibility === "hidden") return false;
      cur = cur.parentElement;
    }
  }
  if (typeof el.getClientRects === "function" && el.getClientRects().length === 0) {
    return false;
  }
  return true;
}

function effectiveSurfaceZIndex(node) {
  if (typeof window === "undefined" || typeof window.getComputedStyle !== "function") return 0;
  let cur = node;
  while (cur && cur.nodeType === 1) {
    const z = Number.parseInt(window.getComputedStyle(cur).zIndex, 10);
    if (Number.isFinite(z)) return z;
    cur = cur.parentElement;
  }
  return 0;
}

export function isOnTopmostSurface(rootEl) {
  if (!rootEl || typeof document === "undefined") return false;
  if (document.querySelector('[data-testid="app-dialog"], [data-testid="key-manager-drawer-root"]')) {
    return false;
  }
  const openMenus = Array.from(document.querySelectorAll(`[${OPEN_MENU_ATTR}]`));
  if (openMenus.some((node) => isElementVisible(node) && !node.contains(rootEl))) return false;
  const surfaces = Array.from(
    document.querySelectorAll('.mat-modal-backdrop, .modal-backdrop, .send-overlay.show, [data-modal-layer], [role="dialog"]'),
  ).filter((node) => isElementVisible(node));
  if (surfaces.length === 0) return true;
  let topSurface = null;
  let topZ = -Infinity;
  for (const node of surfaces) {
    const z = effectiveSurfaceZIndex(node);
    if (topSurface === null || z > topZ || (z === topZ && !node.contains(topSurface))) {
      topZ = z;
      topSurface = node;
    }
  }
  return !topSurface || topSurface.contains(rootEl);
}

/** 计算某个 `(providerId, model)` 改能力后会让哪些正在使用它的槽位出现能力不符（仅提醒，绝不自动解绑）。 */
export function findBrokenSlotsForModel(snapshot, providerId, model) {
  if (!snapshot?.slots || !providerId || !model?.id) return [];
  const broken = [];
  for (const def of AI_SLOT_DEFS) {
    const binding = snapshot.slots[def.id];
    if (!binding || binding.mode !== "registry_ref") continue;
    if (binding.provider_id === providerId && binding.model_id === model.id) {
      if (slotModelMatch(def.id, model, { forEdit: false }) !== "match") {
        broken.push(def.label);
      }
    }
    if (
      def.id === "draw_image"
      && binding.provider_id === providerId
      && binding.extras?.edit_model_id === model.id
      && slotModelMatch("draw_image", model, { forEdit: true }) !== "match"
    ) {
      broken.push("画板改图");
    }
    if (
      binding.fallback?.provider_id === providerId
      && binding.fallback?.model_id === model.id
      && slotModelMatch(def.id, model, { forEdit: false }) !== "match"
    ) {
      broken.push(`${def.label}（备用）`);
    }
  }
  return [...new Set(broken)];
}

export function resolveKeyInputPlaceholder(vendor, protoInfo, regionId = "") {
  if (protoInfo?.id === "doubao_ws" || vendor?.id === "doubao") {
    return "粘贴 API Key 或旧版 APPID:Token";
  }
  if (protoInfo?.id === "edge_tts" || vendor?.id === "edge_tts") {
    return "免密钥，无需填写";
  }
  if (protoInfo?.id === "gpt_sovits" || vendor?.id === "gpt_sovits") {
    return "免密可留空；服务端开启鉴权时再填 Token";
  }
  if (vendor?.id === "dashscope" && regionId === "token_plan") {
    return "粘贴百炼套餐密钥（sk-sp-...）";
  }
  if (Array.isArray(vendor?.key_prefix_hints) && vendor.key_prefix_hints.length > 0) {
    const primary = vendor.key_prefix_hints.find((h) => h && h !== "sk-sp-") || vendor.key_prefix_hints[0];
    if (primary) return `粘贴密钥（通常以 ${primary} 开头）`;
  }
  if (vendor?.is_local) return "本机免密可留空；如需令牌再填";
  return protoInfo?.keyPlaceholder ? `粘贴密钥（${protoInfo.keyPlaceholder}）` : "粘贴 API Key";
}

export function findCatalogVendor(catalog, vendorId) {
  if (!vendorId || !Array.isArray(catalog?.vendors)) return null;
  return catalog.vendors.find((v) => v && v.id === vendorId) || null;
}

export function buildCapabilityBadges(model, requiredCap) {
  const eff = effectiveModelCapabilities(model);
  if (eff.length === 0) {
    if (isJevModelId(model.id)) {
      return [{ key: "jev", label: "Jev 决策", hit: requiredCap === "jev" }];
    }
    return [{ key: "unlabeled", label: "未标注", hit: false }];
  }
  const sorted = [...eff].sort((a, b) => Number(b === requiredCap) - Number(a === requiredCap));
  return sorted.slice(0, 4).map((c) => ({
    key: c,
    label: AI_CAPABILITY_LABELS[c] || c,
    hit: c === requiredCap,
  }));
}

/** 测试结果的身份键：模型、改图模式、密钥与地址任一变化都要丢掉上一次结果。 */
export function slotTestTargetKey(target) {
  if (!target) return "";
  const provider = target.provider;
  const forEdit = target.forEdit ? "1" : "0";
  const reason = target.untestableReason || "";
  if (!provider?.id) return `missing::${target.modelId || ""}::${forEdit}::${reason}`;
  return [
    provider.id,
    target.modelId || "",
    forEdit,
    provider.has_key ? "1" : "0",
    provider.key_hint || "",
    provider.base_url || "",
    provider.enabled ? "1" : "0",
    reason,
  ].join("::");
}

export function slotProbeTitle(slotId, protocol) {
  if (slotId === "voice_tts") {
    if (protocol === "deepgram") return "手动合成「Hello」测试当前英文音色，只测这一个，不保存";
    return protocol === "edge_tts"
      ? "手动合成「你好」测试当前朗读音色（免费），只测这一个，不保存"
      : "手动发 1 次最小合成（「你好」）测试当前模型与音色，只测这一个，不保存";
  }
  if (slotId === "voice_asr") return "手动发 1 秒测试音频验证当前语音识别模型，只测这一个，不保存";
  if (slotId === "voice_vision") return "手动发 1 张 32×32 小图验证当前视觉模型，只测这一个，不保存";
  if (slotId === "voice_llm") return "手动发 1 次最小流式对话与工具测试，只测这一个，不保存";
  return "手动发 1 次最小推理验证当前模型（可能产生极少量费用），只测这一个，不保存";
}

/** 从当前音色表单抽出合法 extras。非法语速、控制字符和超长参考原话直接丢掉，不拦测试。 */
export function buildVoiceTtsProbeExtras(provider, modelId, drafts) {
  const extras = {};
  if (!provider) return extras;
  const voice = String(drafts?.voice || "").trim();
  if (voice) extras.voice = voice;
  const speedFixed = provider.protocol === "dashscope" && isDashscopeMultimodalTtsModel(modelId);
  if (!speedFixed) {
    const rawSpeed = String(drafts?.speed || "").trim();
    if (rawSpeed) {
      const parsed = Number(rawSpeed);
      if (Number.isFinite(parsed) && parsed >= 0.5 && parsed <= 2.0) extras.speed = parsed;
    }
  }
  if (provider.protocol === "gpt_sovits") {
    const prompt = String(drafts?.prompt || "");
    if (!/[\u0000-\u001f\u007f-\u009f]/.test(prompt)) {
      const trimmed = prompt.trim();
      if (trimmed && [...trimmed].length <= 500) extras.prompt_text = trimmed;
    }
  }
  return extras;
}
