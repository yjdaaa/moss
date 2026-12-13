// Jev 判停模型：云端与本地型号归一、多供应商表单、摘要与保存载荷。

import { cleanUrlInput, formatCloudProfileLabel, isOpenRouterHttpsUrl } from "./sections.js";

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
export const DEFAULT_JEV_DECISIONS_URL = "https://openrouter.ai/api/alpha/decisions";
export const JEV_PRESET_MODELS = [
  { id: "typesafe/jev-1.14", hint: "推荐 · 语音筛选与决策" },
  { id: "typesafe/jev-1.13", hint: "经典版 · 加工反馈" },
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

export function isLocalLayaJevModel(rawModel) {
  return canonicalLocalJevModel(rawModel) === LOCAL_LAYA_JEV_MODEL;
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

export function jevModelError(rawModel) {
  const model = String(rawModel || "").trim();
  if (!model) return "请选择或填写 Jev 模型名称（如 typesafe/jev-1.14）";
  if (model.length > 64 || model.includes("..") || !/^typesafe\/jev-[A-Za-z0-9._-]+$/.test(model)) {
    return "Jev 模型须以 typesafe/jev- 开头（如 typesafe/jev-1.14 或 typesafe/jev-1.13）";
  }
  return "";
}

export function jevUrlError(rawUrl) {
  const url = cleanUrlInput(rawUrl);
  if (!url) return "";
  if (/[<>\s]/.test(url)) return "Jev 地址不能包含空白或占位符";
  if (!/^https:\/\/|^http:\/\/(?:127\.0\.0\.1|localhost|\[::1\])(?::\d+)?(?:\/|$)/i.test(url)) {
    return "Jev 云端地址须以 https:// 开头（本机调试可用 http://127.0.0.1）";
  }
  return "";
}

export function jevCloudProfiles(status) {
  return Array.isArray(status?.jev?.profiles) ? status.jev.profiles : [];
}

export function builtinJevForm(status, targetProfileId = "") {
  const jev = status?.jev || {};
  const local = status?.local?.settings || {};
  const rawModel = jev.model || local.jev_model || DEFAULT_JEV_MODEL;
  const cloudModel = isLocalJevModel(rawModel) ? DEFAULT_JEV_MODEL : rawModel;
  const voiceEnabled = Boolean(jev.voice_enabled ?? local.jev_filter_enabled);
  const feedbackEnabled = Boolean(jev.feedback_enabled);
  const profiles = jevCloudProfiles(status);
  if (!targetProfileId && !Array.isArray(jev.profiles)) {
    return {
      api_key: "",
      model: cloudModel,
      voice_enabled: voiceEnabled,
      feedback_enabled: feedbackEnabled,
    };
  }
  const activeId = targetProfileId || jev.active_id || profiles[0]?.id || "default";
  const chosen = profiles.find((p) => p.id === activeId) || null;
  const chosenModel = chosen?.model && !isLocalJevModel(chosen.model) ? chosen.model : cloudModel;
  return {
    profile_id: activeId,
    name: chosen?.name || "",
    url: chosen ? chosen.url || DEFAULT_JEV_DECISIONS_URL : DEFAULT_JEV_DECISIONS_URL,
    api_key: "",
    model: chosen ? chosenModel : DEFAULT_JEV_MODEL,
    voice_enabled: voiceEnabled,
    feedback_enabled: feedbackEnabled,
  };
}

/** 同步 Jev 模型卡片草稿：仅在同一供应商内保留未保存输入（如手填 api_key），切换到不同供应商时清空密钥并重置表单。 */
export function syncJevDraft(prevBaseline, nextBaseline, currentForm) {
  const prev = prevBaseline || nextBaseline;
  if (!currentForm) return { ...nextBaseline };
  const hasProfileId = "profile_id" in nextBaseline || "profile_id" in currentForm;
  const sameProfile = !hasProfileId || (currentForm.profile_id || "") === (nextBaseline.profile_id || "");
  if (!sameProfile) {
    return {
      ...nextBaseline,
      api_key: "",
    };
  }
  const base = {
    api_key: currentForm.api_key || "",
    model: currentForm.model !== prev.model ? currentForm.model : nextBaseline.model,
    voice_enabled:
      currentForm.voice_enabled !== prev.voice_enabled ? currentForm.voice_enabled : nextBaseline.voice_enabled,
    feedback_enabled:
      currentForm.feedback_enabled !== prev.feedback_enabled
        ? currentForm.feedback_enabled
        : nextBaseline.feedback_enabled,
  };
  if (hasProfileId) {
    base.profile_id = nextBaseline.profile_id || currentForm.profile_id || "default";
    base.name = currentForm.name !== prev.name ? currentForm.name : nextBaseline.name || "";
    base.url = currentForm.url !== prev.url ? currentForm.url : nextBaseline.url || DEFAULT_JEV_DECISIONS_URL;
  }
  return base;
}

export function builtinJevKeyPlaceholder(status, selectedProfile = null, currentUrl = DEFAULT_JEV_DECISIONS_URL) {
  if (selectedProfile ? selectedProfile.key_set : status?.jev?.key_set) {
    return "已设置（留空则沿用已保存的密钥）";
  }
  const effectiveUrl = cleanUrlInput(currentUrl || selectedProfile?.url || status?.jev?.url || DEFAULT_JEV_DECISIONS_URL);
  if (isOpenRouterHttpsUrl(effectiveUrl) && status?.jev?.openrouter_llm_key_set) {
    return "留空将自动复用“大模型”已保存的 OpenRouter 密钥";
  }
  return isOpenRouterHttpsUrl(effectiveUrl) ? "未设置（请输入 OpenRouter API Key）" : "未设置（请输入该服务 API Key）";
}

/** 加工反馈的生效视图：优先采用后端统一解析器返回的 feedback_* 字段，兼容未带该字段的旧状态对象。 */
export function jevFeedbackView(status) {
  const jev = status?.jev || {};
  const rawModel = jev.model || status?.local?.settings?.jev_model || DEFAULT_JEV_MODEL;
  const localId = canonicalLocalJevModel(rawModel);
  const isLocal = Boolean(localId);
  const profiles = jevCloudProfiles(status);
  const activeProfile = profiles.find((p) => p.id === jev.active_id) || profiles[0] || null;
  const activeUrl = activeProfile?.url || jev.url || DEFAULT_JEV_DECISIONS_URL;
  const isOfficialOr = isOpenRouterHttpsUrl(activeUrl);

  if (typeof jev.feedback_ready === "boolean") {
    const fallbackModel = isLocal ? localId : DEFAULT_JEV_MODEL;
    return {
      ready: jev.feedback_ready,
      model: String(jev.feedback_model || fallbackModel).trim() || fallbackModel,
      source: String(jev.feedback_source || ""),
      reason: String(jev.feedback_reason || ""),
      isLocal,
      isOfficialOr,
    };
  }
  if (isLocal) {
    const installed = isSpecificLocalJevInstalled(status, localId);
    return {
      ready: installed,
      model: localId,
      source: "local_jev",
      reason: installed ? "" : "本地 Jev 模型尚未下载",
      isLocal: true,
      isOfficialOr: false,
    };
  }
  if (isOfficialOr) {
    const ready = Boolean(jev.key_set || jev.openrouter_llm_key_set || status?.local?.jev_key_configured);
    return {
      ready,
      model: rawModel || DEFAULT_JEV_MODEL,
      source: jev.key_set ? "openrouter" : jev.openrouter_llm_key_set ? "openrouter_llm_reuse" : "unconfigured",
      reason: ready ? "" : "未配置官方 OpenRouter API Key",
      isLocal: false,
      isOfficialOr: true,
    };
  }
  const hasSavedOrProfile = profiles.some(
    (p) => isOpenRouterHttpsUrl(p.url || DEFAULT_JEV_DECISIONS_URL) && Boolean(p.key_set),
  );
  const ready = Boolean(hasSavedOrProfile || jev.openrouter_llm_key_set);
  return {
    ready,
    model: DEFAULT_JEV_MODEL,
    source: hasSavedOrProfile ? "openrouter_fallback" : jev.openrouter_llm_key_set ? "openrouter_llm_reuse" : "unconfigured",
    reason: ready ? "" : "加工反馈只支持官方 OpenRouter / 本地 Jev，当前自定义中转不用于加工反馈",
    isLocal: false,
    isOfficialOr: false,
  };
}

export function builtinJevSummary(status) {
  const rawModel = status?.jev?.model || status?.local?.settings?.jev_model || DEFAULT_JEV_MODEL;
  const isLocal = isLocalJevModel(rawModel);
  const voiceOn = Boolean(status?.jev?.voice_enabled ?? status?.local?.settings?.jev_filter_enabled);
  const feedbackOn = Boolean(status?.jev?.feedback_enabled);
  const profiles = jevCloudProfiles(status);
  const multiSuffix = profiles.length > 1 ? `（已存 ${profiles.length} 套）` : "";
  const activeProfile = profiles.find((p) => p.id === status?.jev?.active_id) || profiles[0] || null;
  const activeUrl = activeProfile?.url || status?.jev?.url || DEFAULT_JEV_DECISIONS_URL;
  const isOfficialOr = isOpenRouterHttpsUrl(activeUrl);
  const cloudKeyReady = Boolean(
    status?.jev?.key_set ||
      (isOfficialOr && status?.jev?.openrouter_llm_key_set) ||
      (!isLocal && status?.local?.jev_key_configured)
  );
  if (voiceOn && isLocal) {
    return cloudKeyReady ? `使用本地模型（云端设置作备用${multiSuffix}）` : "使用本地模型";
  }
  if (!voiceOn && feedbackOn && isLocal) {
    return cloudKeyReady ? `加工反馈开（本地模型） · 云端设置作备用${multiSuffix}` : "加工反馈开（本地模型）";
  }
  const fb = jevFeedbackView(status);
  if (!cloudKeyReady && !(feedbackOn && fb.ready)) {
    if (feedbackOn && !fb.ready && !isOfficialOr) {
      return "加工反馈未就绪（只支持官方 OpenRouter / 本地 Jev）";
    }
    return "未配置";
  }
  const model = isLocal ? DEFAULT_JEV_MODEL : rawModel;
  const displayTarget =
    activeProfile && (activeProfile.name || profiles.length > 1)
      ? `${formatCloudProfileLabel(activeProfile, "jev")}${multiSuffix}`
      : model;
  const feedbackScope = !feedbackOn
    ? ""
    : !fb.ready
      ? !isOfficialOr
        ? "加工反馈未就绪（只支持官方 OpenRouter / 本地 Jev）"
        : "加工反馈未就绪（缺官方 OpenRouter 密钥）"
      : !isOfficialOr
        ? `加工反馈开（官方 OpenRouter · ${fb.model}）`
        : `加工反馈开（${fb.model}）`;
  if (!voiceOn && feedbackOn) {
    return `${feedbackScope} · 语音待用 ${displayTarget}`;
  }
  const scopes = [voiceOn ? "语音筛选开" : "", feedbackScope].filter(Boolean);
  return scopes.length ? `${scopes.join(" + ")} · ${displayTarget}` : `已配密钥（未启用） · ${displayTarget}`;
}

export function jevFingerprint(form) {
  const url = cleanUrlInput(form?.url || DEFAULT_JEV_DECISIONS_URL) || DEFAULT_JEV_DECISIONS_URL;
  return JSON.stringify([url, String(form?.api_key || "").trim(), String(form?.model || "").trim()]);
}

/**
 * 构造 Jev 决策卡片的保存载荷：
 * 当当前实际路由为本地 Jev（`OneJev 1.6` 或 `Laya`）且用户未主动修改云端模型名时，
 * 保留当前本地模型 ID（只更新开关或备用 OpenRouter 密钥），绝不把本地离线路由悄悄覆写成云端模型；
 * 若本地权重已卸载且用户显式手填了云端 API Key，则按表单云端模型提交。
 */
export function builtinJevSavePayload(status, form, baseline) {
  const rawModel = status?.local?.settings?.jev_model || status?.jev?.model || DEFAULT_JEV_MODEL;
  const activeLocalId = canonicalLocalJevModel(rawModel);
  const isCurrentLocal = Boolean(activeLocalId);
  const localInstalled = activeLocalId ? isSpecificLocalJevInstalled(status, activeLocalId) : false;
  const typedKey = String(form?.api_key || "").trim();
  const typedModel = String(form?.model || DEFAULT_JEV_MODEL).trim();
  const baseModel = String(baseline?.model || DEFAULT_JEV_MODEL).trim();
  const modelChanged = typedModel !== baseModel;
  const switchUninstalledLocalToCloud = isCurrentLocal && !localInstalled && Boolean(typedKey);
  const preserveLocal = isCurrentLocal && !modelChanged && !switchUninstalledLocalToCloud && !form?.is_creating_new;
  const payload = {
    api_key: String(form?.api_key || ""),
    model: preserveLocal ? activeLocalId : typedModel,
    voice_enabled: Boolean(form?.voice_enabled),
    feedback_enabled: Boolean(form?.feedback_enabled),
  };
  if (typeof form?.profile_id === "string" && form.profile_id.trim()) {
    payload.profile_id = form.profile_id.trim();
  }
  if (typeof form?.active_profile === "string" && form.active_profile.trim()) {
    payload.active_profile = form.active_profile.trim();
  } else if (form?.is_creating_new) {
    payload.active_profile = payload.profile_id || "default";
  }
  if (typeof form?.name === "string" && (form.name.trim() || form.profile_id)) {
    payload.name = form.name.trim();
  }
  if (typeof form?.url === "string" && form.url.trim()) {
    payload.url = cleanUrlInput(form.url);
  }
  return payload;
}
