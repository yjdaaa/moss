// 本地 Jev 型号归一与账本模型校验。
import {
  cleanUrlInput,
  isOpenRouterHttpsUrl,
  isTypeSafeHttpsUrl,
} from "./sections.js";

export const DEFAULT_JEV_MODEL = "typesafe/jev-1.14";
export const LOCAL_LAYA_JEV_MODEL = "laya_multilingual";
export const LOCAL_ONEJEV_0_8B_MODEL = "onejev_1_6_0_8b";
export const LOCAL_ONEJEV_4B_MODEL = "onejev_1_6_4b";
export const LOCAL_ONEJEV_9B_MODEL = "onejev_1_6_9b";
export const LOCAL_JEV_FALLBACK_MODELS = [
  { id: LOCAL_ONEJEV_0_8B_MODEL, label: "OneJev 1.6（0.8B 极速图文，Q8_0）" },
  { id: LOCAL_ONEJEV_4B_MODEL, label: "OneJev 1.6（4B 均衡图文，Q4_K_M）" },
  { id: LOCAL_ONEJEV_9B_MODEL, label: "OneJev 1.6（9B 旗舰图文，Q4_K_M）" },
  { id: LOCAL_LAYA_JEV_MODEL, label: "Laya 多语言决策（322M，中英 100+ 语言）" },
];

export function canonicalLocalJevModel(rawModel) {
  const model = String(rawModel || "").trim();
  if (!model) return "";
  const lower = model.toLowerCase();
  if (
    lower === "laya_multilingual" ||
    lower === "laya/multilingual" ||
    lower === "convaiinnovations/laya-multilingual" ||
    lower === "local/laya-multilingual"
  ) {
    return LOCAL_LAYA_JEV_MODEL;
  }
  if (
    lower === "onejev_1_6_0_8b" ||
    lower === "omnijev/onejev1.6-0.8b" ||
    lower === "onejev1.6-0.8b" ||
    lower === "onejev-1.6-0.8b" ||
    lower === "local/onejev-1.6-0.8b"
  ) {
    return LOCAL_ONEJEV_0_8B_MODEL;
  }
  if (
    lower === "onejev_1_6_4b" ||
    lower === "omnijev/onejev1.6-4b" ||
    lower === "onejev1.6-4b" ||
    lower === "onejev-1.6-4b" ||
    lower === "local/onejev-1.6-4b"
  ) {
    return LOCAL_ONEJEV_4B_MODEL;
  }
  if (
    lower === "onejev_1_6_9b" ||
    lower === "omnijev/onejev1.6-9b" ||
    lower === "onejev1.6-9b" ||
    lower === "onejev-1.6-9b" ||
    lower === "local/onejev-1.6-9b"
  ) {
    return LOCAL_ONEJEV_9B_MODEL;
  }
  return "";
}

export function isLocalOneJevModel(rawModel) {
  const id = canonicalLocalJevModel(rawModel);
  return Boolean(id && id !== LOCAL_LAYA_JEV_MODEL);
}

export function isLocalJevModel(rawModel) {
  return Boolean(canonicalLocalJevModel(rawModel));
}

export function isSpecificLocalJevInstalled(status, canonicalId) {
  if (!canonicalId) return false;
  const allLocal = Array.isArray(status?.local?.models) ? status.local.models : [];
  const item = allLocal.find((m) => m && m.id === canonicalId);
  if (item) return Boolean(item.installed);
  const rawActive = status?.local?.settings?.jev_model || status?.jev?.model || "";
  if (canonicalLocalJevModel(rawActive) === canonicalId) {
    return Boolean(status?.jev?.local_installed);
  }
  return false;
}

export function isValidOpenRouterJevModel(rawModel) {
  const model = String(rawModel || "").trim();
  return (
    Boolean(model) &&
    model.length <= 64 &&
    !model.includes("..") &&
    /^typesafe\/jev-[A-Za-z0-9._-]+$/.test(model)
  );
}

export function isValidTypeSafeJevModel(rawModel) {
  const model = String(rawModel || "").trim();
  return (
    Boolean(model) &&
    model.length <= 64 &&
    !model.includes("..") &&
    /^jev-[A-Za-z0-9._-]+$/.test(model)
  );
}

function inferJevTargetFlavor(rawUrl) {
  const cleaned = cleanUrlInput(rawUrl);
  if (!cleaned) return "generic";
  if (isTypeSafeHttpsUrl(cleaned)) return "typesafe";
  if (isOpenRouterHttpsUrl(cleaned)) return "openrouter";
  try {
    const parsed = new URL(/^https?:\/\//i.test(cleaned) ? cleaned : `https://${cleaned}`);
    const host = parsed.hostname.toLowerCase();
    if (host === "typesafe.ai" || host.endsWith(".typesafe.ai")) {
      return "typesafe";
    }
    if (host === "openrouter.ai" || host.endsWith(".openrouter.ai")) {
      return "openrouter";
    }
  } catch {
    // 非法 URL 交给上层地址校验处理，这里按通用规则校验模型格式
  }
  return "generic";
}

export function jevModelError(rawModel, rawUrl = "") {
  const model = String(rawModel || "").trim();
  const flavor = inferJevTargetFlavor(rawUrl);
  if (flavor === "typesafe") {
    if (!model) return "请选择或填写 Jev 模型名称（如 jev-latest）";
    if (!isValidTypeSafeJevModel(model)) {
      return "TypeSafe 官方直连模型须以 jev- 开头（如 jev-latest）";
    }
    return "";
  }
  if (flavor === "openrouter") {
    if (!model) return "请选择或填写 Jev 模型名称（如 typesafe/jev-1.14）";
    if (!isValidOpenRouterJevModel(model)) {
      return "OpenRouter 的 Jev 模型须以 typesafe/jev- 开头（如 typesafe/jev-1.14 或 typesafe/jev-1.13）";
    }
    return "";
  }
  if (!model) return "请选择或填写 Jev 模型名称（如 typesafe/jev-1.14 或 jev-latest）";
  if (!isValidOpenRouterJevModel(model) && !isValidTypeSafeJevModel(model)) {
    return "Jev 模型须为 typesafe/jev-*（如 typesafe/jev-1.14）或 jev-*（如 jev-latest）";
  }
  return "";
}

export function jevFeedbackView(status) {
  const jev = status?.jev;
  return {
    ready: Boolean(jev?.feedback_ready),
    model: jev?.feedback_model || "",
    source: jev?.feedback_source || "unconfigured",
    reason: jev?.feedback_reason || "",
  };
}
