// 供应商地址规范化、密钥误贴/套餐拦截、范围校验、画板改图授权与错误码辅助。
import {
  FALLBACK_AI_CATALOG,
  analyzePastedProviderUrl,
  matchVendorByUrl,
  suggestVendorsByKeyPrefix,
} from "./aiCatalog.js";
import { AI_EDIT_CONSENT_V2_PREFIX, slotDisplayName } from "./aiProviderPresets.js";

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

export function isDrawAiTargetChanged(res) {
  return res?.status === 409 && aiProviderErrorCode(res) === "draw_ai_target_changed";
}

const TOKEN_PLAN_CHAT_ONLY_SLOTS = new Set(["voice_llm", "draw_text"]);

/** 判断是否为阿里云百炼 Token Plan 套餐密钥（`sk-sp-` 前缀，仅支持文本对话）。 */
export function isDashscopeTokenPlanKey(rawKey) {
  return typeof rawKey === "string" && /^sk-sp-/i.test(rawKey.trim());
}

/**
 * 校验阿里云百炼 `sk-sp-` 套餐密钥是否与指定槽位集合冲突；
 * 若包含任一非对话槽位（如生图、视觉、语音合成/识别、Jev），返回明确中文提示，否则返回空串。
 */
export function dashscopeTokenPlanKeyError(rawKey, slotOrSlots) {
  if (!isDashscopeTokenPlanKey(rawKey)) return "";
  const list = Array.isArray(slotOrSlots)
    ? slotOrSlots
    : (slotOrSlots ? [slotOrSlots] : []);
  const blocked = [];
  const seen = new Set();
  for (const s of list) {
    const id = String(s || "").trim();
    if (!id || TOKEN_PLAN_CHAT_ONLY_SLOTS.has(id) || seen.has(id)) continue;
    seen.add(id);
    blocked.push(slotDisplayName(id));
  }
  if (blocked.length === 0) return "";
  return `这是阿里云百炼 Token Plan 套餐密钥（sk-sp-），仅支持文本对话，不能用于「${blocked.join(" / ")}」；请改用百炼按量计费 API Key。`;
}

function normalizeTargetVendorId(rawVendorId) {
  const id = String(rawVendorId || "").trim();
  if (!id) return "";
  if (id === "gemini_native") return "gemini";
  if (id === "doubao_ws") return "doubao";
  return id;
}

/** 推导已保存供应商对应的目录厂商 ID（兼容历史未显式落库 `vendor_id` 的旧记录）。 */
export function resolveProviderVendorId(provider, catalog = null) {
  if (!provider || typeof provider !== "object") return "";
  if (typeof provider.vendor_id === "string" && provider.vendor_id.trim()) {
    return normalizeTargetVendorId(provider.vendor_id);
  }
  const effectiveCatalog = Array.isArray(catalog?.vendors) ? catalog : FALLBACK_AI_CATALOG;
  const hit = provider.base_url ? matchVendorByUrl(effectiveCatalog, provider.base_url) : null;
  if (hit?.vendor?.id) return hit.vendor.id;
  switch (provider.protocol) {
    case "openrouter":
      return "openrouter";
    case "typesafe":
      return "typesafe";
    case "dashscope":
      return "dashscope";
    case "gemini_native":
      return "gemini";
    case "doubao_ws":
      return "doubao";
    case "edge_tts":
      return "edge_tts";
    case "gpt_sovits":
      return "gpt_sovits";
    case "deepgram":
      return "deepgram";
    case "fish_audio":
      return "fish_audio";
    case "elevenlabs":
      return "elevenlabs";
    case "assemblyai":
      return "assemblyai";
    case "local_gateway":
      return provider.gateway_preset || "custom_loopback";
    case "openai_compat":
    default:
      return "custom_openai_compat";
  }
}

/**
 * 纯离线基于 `suggestVendorsByKeyPrefix` 检测跨厂商密钥前缀误贴（零联网、零日志）。
 * - 当输入明显属于别家唯一前缀（如在百炼里贴 `sk-or-` / `AIza` / `sk-proj-`）时返回
 *   `{ suggestedVendorId, suggestedVendorName }`；
 * - 可选第 4 参数 `slotOrSlots`：当目标为百炼且粘贴了 `sk-sp-` 套餐密钥、同时涉及非对话槽位时，
 *   返回 `{ suggestedVendorId: "dashscope", suggestedVendorName, tokenPlanBlocked: true, message }`；
 * - 其余情况（匹配、通用 `sk-` 前缀、自定义中转或过短）返回 `null`。
 */
export function detectKeyVendorMismatch(rawKey, targetVendorId, catalog = null, slotOrSlots = null) {
  const target = normalizeTargetVendorId(targetVendorId);
  const effectiveCatalog = Array.isArray(catalog?.vendors) ? catalog : FALLBACK_AI_CATALOG;

  if (target && target !== "custom_openai_compat") {
    const suggested = suggestVendorsByKeyPrefix(effectiveCatalog, rawKey).filter((v) => v?.id);
    if (suggested.length === 1 && suggested[0].id !== target) {
      return {
        suggestedVendorId: suggested[0].id,
        suggestedVendorName: suggested[0].name || suggested[0].id,
      };
    }
  }

  if (slotOrSlots) {
    const tokenPlanMsg = dashscopeTokenPlanKeyError(rawKey, slotOrSlots);
    if (tokenPlanMsg) {
      const dsVendor = effectiveCatalog.vendors.find((v) => v?.id === "dashscope");
      return {
        suggestedVendorId: "dashscope",
        suggestedVendorName: dsVendor?.name || "阿里云百炼 DashScope",
        tokenPlanBlocked: true,
        message: tokenPlanMsg,
      };
    }
  }

  return null;
}

function isPrivateOrLoopbackHostForCustomHttps(hostname) {
  const clean = String(hostname || "").trim().replace(/^\[|\]$/g, "").toLowerCase();
  if (!clean) return true;
  if (
    clean === "localhost"
    || clean === "127.0.0.1"
    || clean === "::1"
    || clean === "::"
    || clean === "0.0.0.0"
    || clean.endsWith(".localhost")
    || clean.endsWith(".local")
  ) {
    return true;
  }
  const v4 = clean.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (v4) {
    const parts = v4.slice(1).map(Number);
    if (parts.some((n) => n < 0 || n > 255)) return true;
    const [a, b] = parts;
    return (
      a === 0
      || a === 10
      || a === 127
      || (a === 172 && b >= 16 && b <= 31)
      || (a === 192 && b === 168)
      || (a === 169 && b === 254)
      || (a === 100 && b >= 64 && b <= 127)
    );
  }
  if (clean.includes(":")) {
    return /^f[cd][0-9a-f]{2}:/.test(clean) || /^fe[89ab][0-9a-f]:/.test(clean) || clean.startsWith("::ffff:127.") || clean.startsWith("::ffff:10.") || clean.startsWith("::ffff:192.168.");
  }
  return !clean.includes(".");
}

/**
 * 校验「自定义 HTTPS 兼容地址」输入：严格拦截明文 HTTP、WS 及本机/内网 IP，并提示改走本机网关。
 */
export function validateCustomHttpsProviderUrl(rawUrl, catalog = null) {
  const raw = typeof rawUrl === "string" ? rawUrl.trim() : "";
  if (!raw) return { ok: false, empty: true, error: "", baseUrl: "", dashscopeSuggestion: null };
  const effectiveCatalog = Array.isArray(catalog?.vendors) ? catalog : FALLBACK_AI_CATALOG;
  const baseCheck = analyzePastedProviderUrl(effectiveCatalog, raw);
  if (!baseCheck.ok) {
    return {
      ok: false,
      empty: false,
      error: baseCheck.error || "地址格式无效，请输入公网 https:// 地址。",
      baseUrl: "",
      dashscopeSuggestion: null,
    };
  }
  let parsed;
  try {
    parsed = new URL(baseCheck.base_url);
  } catch {
    return { ok: false, empty: false, error: "地址格式无效，请检查后重试。", baseUrl: "", dashscopeSuggestion: null };
  }
  if (parsed.protocol !== "https:") {
    return {
      ok: false,
      empty: false,
      error: "自定义兼容地址只支持公网 https://；本机或局域网服务请改选「本机网关」。",
      baseUrl: "",
      dashscopeSuggestion: null,
    };
  }
  if (isPrivateOrLoopbackHostForCustomHttps(parsed.hostname)) {
    return {
      ok: false,
      empty: false,
      error: "自定义兼容地址不允许指向本机或内网 IP；本机服务请改选「本机网关」。",
      baseUrl: "",
      dashscopeSuggestion: null,
    };
  }
  return {
    ok: true,
    empty: false,
    error: "",
    baseUrl: baseCheck.base_url,
    dashscopeSuggestion: suggestDashscopeProtocolForDraft({ protocol: "openai_compat", base_url: baseCheck.base_url }),
  };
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
  const scope = ch?.binding_scope;
  const rev = status?.registry_revision;
  if (ch?.binding_mode !== "registry_ref" || ch.readiness !== "ready") return null;
  if (!Number.isSafeInteger(rev) || rev < 0) return null;
  if (typeof ch.provider_id !== "string" || !ch.provider_id.trim()
    || typeof ch.protocol !== "string" || !ch.protocol.trim() || scope?.protocol !== ch.protocol
    || typeof scope.canonical_origin !== "string" || !scope.canonical_origin.trim()
    || typeof scope.approved_service_path_prefix !== "string") return null;
  return {
    provider_id: ch.provider_id,
    protocol: ch.protocol,
    binding_scope: {
      protocol: scope.protocol,
      canonical_origin: scope.canonical_origin,
      approved_service_path_prefix: scope.approved_service_path_prefix,
    },
    registry_revision: rev,
  };
}
