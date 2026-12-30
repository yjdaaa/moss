// 语音中心可用性、模型绑定摘要与协议工具。
import { aiProtocolInfo } from "../shared/ai/aiProviders.js";

export function voiceBindingReady(binding) {
  return binding?.binding_mode === "registry_ref" && binding.valid === true;
}

export function voiceBindingSummary(binding) {
  if (binding?.binding_mode === "corrupted") return binding.reason || "模型配置损坏";
  if (binding?.binding_mode !== "registry_ref") return "未绑定";
  const target = [binding.provider_name || binding.provider_id, binding.model_id, binding.voice].filter(Boolean).join(" · ");
  return voiceBindingReady(binding) ? target : [target, binding.reason || "绑定不可用"].filter(Boolean).join(" · ");
}

export const VOICE_POLL_MS = 4000;

/** 只有 MOSS 桌面端（Tauri 窗口、本机后端、有桌面会话）才显示语音中心入口（A-69）。 */
export function voiceCenterAvailable({ hasInvoke, desktopSession, remote }) {
  return Boolean(hasInvoke) && Boolean(desktopSession) && !remote;
}

function isAlibabaCompatHost(host) {
  const lower = String(host || "").toLowerCase();
  return (
    lower === "dashscope.aliyuncs.com" ||
    lower === "dashscope-intl.aliyuncs.com" ||
    lower === "qianwenaiapi.com" ||
    lower.endsWith(".qianwenaiapi.com") ||
    lower === "qwencloudapi.com" ||
    lower.endsWith(".qwencloudapi.com") ||
    lower === "maas.aliyuncs.com" ||
    lower.endsWith(".maas.aliyuncs.com")
  );
}

function cleanSchemeAndWhitespace(text) {
  const trimmed = String(text || "").trim();
  if (!trimmed) return "";
  const cleaned =
    /^(?:https?|wss?):\/\//i.test(trimmed) && !/[<>]/.test(trimmed)
      ? trimmed.replace(/\s+/g, "").replace(/^(https?|wss?):\/\//i, (m) => m.toLowerCase())
      : trimmed;
  return cleaned.replace(/\/+$/, "");
}

function completeAlibabaBareRoot(base) {
  if (!base || !/^https?:\/\//i.test(base)) return base;
  try {
    const parsed = new URL(base);
    if (
      (parsed.pathname === "/" || parsed.pathname === "") &&
      !parsed.search &&
      !parsed.hash &&
      isAlibabaCompatHost(parsed.hostname)
    ) {
      return `${base}/compatible-mode/v1`;
    }
  } catch {
    return base;
  }
  return base;
}

/** 清理多行复制粘贴带入的空白字符、统一小写协议头（保留 `<` `>` 以便拦截占位符），并为千问/百炼裸根域名自动补齐 `/compatible-mode/v1`。 */
export function cleanUrlInput(text) {
  return completeAlibabaBareRoot(cleanSchemeAndWhitespace(text));
}

const DASHSCOPE_KNOWN_MODELS = [
  "qwen-audio-3.1-tts-flash",
  "qwen-audio-3.1-tts-plus",
  "qwen-audio-3.0-tts-flash",
  "qwen-audio-3.0-tts-plus",
  "cosyvoice-v3.5-flash",
  "cosyvoice-v3.5-plus",
  "qwen3-tts-flash",
].sort((a, b) => b.length - a.length);

/** 若克隆音色 ID 带明确模型前缀（`<target_model>-...`），返回绑定的目标模型名。 */
export function inferDashscopeVoiceTargetModel(voiceId) {
  const clean = String(voiceId || "").trim();
  if (!clean) return "";
  const lower = clean.toLowerCase();
  return DASHSCOPE_KNOWN_MODELS.find((model) => lower.startsWith(`${model.toLowerCase()}-`)) || "";
}

export function isDashscopeMultimodalTtsModel(model) {
  const lower = String(model || "").trim().toLowerCase();
  if (!lower) return false;
  const slashIdx = lower.lastIndexOf("/");
  const base = slashIdx >= 0 ? lower.slice(slashIdx + 1) : lower;
  if (base.includes("realtime")) return false;
  return (
    base === "qwen3-tts"
    || base.startsWith("qwen3-tts-")
    || base === "qwen-tts"
    || base.startsWith("qwen-tts-")
  );
}

function isOfficialHttpsHostUrl(url, expectedHost) {
  const trimmed = String(url || "").trim();
  if (!trimmed || /[<>\s\\]/.test(trimmed)) return false;
  if (!/^https:\/\//i.test(trimmed)) return false;
  const afterScheme = trimmed.slice(8);
  const authorityEnd = afterScheme.search(/[/?#]/);
  const authority = authorityEnd >= 0 ? afterScheme.slice(0, authorityEnd) : afterScheme;
  if (!authority || authority.includes("@")) return false;
  const colonIdx = authority.indexOf(":");
  if (colonIdx >= 0 && authority.slice(colonIdx + 1) !== "443") return false;
  try {
    const parsed = new URL(trimmed);
    if (parsed.username || parsed.password) return false;
    return (
      parsed.protocol === "https:" &&
      (parsed.port || "443") === "443" &&
      parsed.hostname.toLowerCase() === expectedHost
    );
  } catch {
    return false;
  }
}

/** 判断目标地址是否为官方 OpenRouter HTTPS 服务（严格对齐后端 `is_openrouter_https_url`：仅允许 `https://openrouter.ai:443`）。 */
export function isOpenRouterHttpsUrl(url) {
  return isOfficialHttpsHostUrl(url, "openrouter.ai");
}

export function isTypeSafeHttpsUrl(url) {
  return isOfficialHttpsHostUrl(url, new URL(aiProtocolInfo("typesafe").defaultBaseUrl).hostname);
}
