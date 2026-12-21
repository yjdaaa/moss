import React, { useCallback, useEffect, useRef, useState } from "react";
import { showConfirm } from "../../appDialog.js";
import {
  AI_CAPABILITY_KEYS,
  AI_CAPABILITY_LABELS,
  AI_PROVIDER_PROTOCOLS,
  AI_SLOT_DEFS,
  AI_SLOT_GROUPS,
  LOCAL_GATEWAY_PRESETS,
  READINESS_LABELS,
  aiProtocolInfo,
  aiProviderErrorMessage,
  allowedImageDialectsForProtocol,
  cleanupLegacySecrets,
  commitLegacyImport,
  createAiProvider,
  deleteAiProvider,
  deleteAiProviderModel,
  effectiveModelCapabilities,
  fetchAiProviders,
  formatScopeDisplay,
  generateIdempotencyKey,
  isFallbackCloudEgress,
  isImportSnapshotChanged,
  isProviderAllowedForSlot,
  isReasoningModelSelected,
  isRegistryConflict,
  localGatewayPresetInfo,
  previewLegacyImport,
  protocolIsKeyless,
  protocolSupportsHttpTest,
  protocolUsesStaticModelPresets,
  providerScopeMayHaveChanged,
  rankSlotModelCandidates,
  refreshAiProviderModels,
  selectProviderById,
  setAiSlotBinding,
  slotAllowsFallback,
  suggestDashscopeProtocolForDraft,
  testAiProvider,
  updateAiProvider,
  upsertAiProviderModel,
} from "../../aiProviders.js";
import {
  FALLBACK_AI_CATALOG,
  analyzePastedProviderUrl,
  compatibleSlotsForVendor,
  fetchAiCatalog,
  matchVendorByUrl,
  peekAiCatalogCache,
  pickVendorDefaultBaseUrl,
  suggestVendorsByKeyPrefix,
} from "../../aiCatalog.js";
import {
  DEFAULT_JEV_DECISIONS_URL,
  DEFAULT_JEV_MODEL,
  DEFAULT_TYPESAFE_JEV_MODEL,
  TYPESAFE_SYSTEMONE_URL,
  isDashscopeMultimodalTtsModel,
  isTypeSafeHttpsUrl,
  jevModelError,
} from "../../voiceState.js";

const QUICK_VENDOR_PICKS = Object.freeze([
  { id: "openrouter", label: "OpenRouter", defaultName: "OpenRouter" },
  { id: "typesafe", label: "TypeSafe", defaultName: "TypeSafe 官方" },
  { id: "dashscope", label: "阿里云百炼", defaultName: "阿里云百炼" },
  { id: "gemini", label: "Gemini", defaultName: "Google Gemini" },
  { id: "openai", label: "OpenAI", defaultName: "OpenAI" },
  { id: "siliconflow", label: "硅基流动", defaultName: "硅基流动" },
  { id: "doubao", label: "豆包语音", defaultName: "豆包语音" },
  { id: "edge_tts", label: "Edge 朗读", defaultName: "Edge 在线朗读" },
  { id: "gpt_sovits", label: "自建克隆", defaultName: "自建声音克隆" },
  { id: "magpie", label: "Magpie", defaultName: "本机 Magpie" },
  { id: "ollama", label: "Ollama", defaultName: "本机 Ollama" },
  { id: "one_api", label: "One API", defaultName: "本机 One API" },
  { id: "custom_openai_compat", label: "自定义", defaultName: "" },
]);

function findCatalogVendor(catalog, vendorId) {
  const vid = String(vendorId || "").trim();
  if (!vid || !Array.isArray(catalog?.vendors)) return null;
  return catalog.vendors.find((v) => v && v.id === vid) || null;
}

function buildCatalogVendorPicks(catalog) {
  const seen = new Set(QUICK_VENDOR_PICKS.map((item) => item.id));
  const extra = [];
  if (Array.isArray(catalog?.vendors)) {
    for (const vendor of catalog.vendors) {
      if (!vendor?.id || vendor.legacy_protocol == null || seen.has(vendor.id)) continue;
      seen.add(vendor.id);
      extra.push({
        id: vendor.id,
        label: vendor.name || vendor.id,
        defaultName: vendor.name || "",
      });
    }
  }
  const customPick = QUICK_VENDOR_PICKS.find((item) => item.id === "custom_openai_compat");
  const prioritized = QUICK_VENDOR_PICKS.filter((item) => item.id !== "custom_openai_compat");
  return customPick ? [...prioritized, ...extra, customPick] : [...prioritized, ...extra];
}

function defaultVendorAndRegionForProtocol(protocol, gatewayPreset = "") {
  switch (protocol) {
    case "openrouter":
      return { vendor_id: "openrouter", region_id: "default" };
    case "typesafe":
      return { vendor_id: "typesafe", region_id: "default" };
    case "dashscope":
      return { vendor_id: "dashscope", region_id: "cn_beijing" };
    case "gemini_native":
      return { vendor_id: "gemini", region_id: "default" };
    case "doubao_ws":
      return { vendor_id: "doubao", region_id: "default" };
    case "edge_tts":
      return { vendor_id: "edge_tts", region_id: "default" };
    case "gpt_sovits":
      return { vendor_id: "gpt_sovits", region_id: "loopback" };
    case "local_gateway": {
      const preset = gatewayPreset || "ollama";
      return { vendor_id: preset, region_id: "loopback" };
    }
    case "openai_compat":
    default:
      return { vendor_id: "custom_openai_compat", region_id: "" };
  }
}

function resolveKeyPlaceholder(vendor, protoInfo, regionId = "") {
  if (protoInfo?.id === "doubao_ws" || vendor?.id === "doubao") {
    return "API Key 或旧版 APPID:Token";
  }
  if (protoInfo?.id === "edge_tts" || vendor?.id === "edge_tts") {
    return "免密钥，无需填写";
  }
  if (protoInfo?.id === "gpt_sovits" || vendor?.id === "gpt_sovits") {
    return "免密可留空；如服务端开启鉴权再填 Token";
  }
  if (vendor?.id === "dashscope" && regionId === "token_plan") {
    return "sk-sp-...";
  }
  if (Array.isArray(vendor?.key_prefix_hints) && vendor.key_prefix_hints.length > 0) {
    const primaryHint = vendor.key_prefix_hints.find((h) => h && h !== "sk-sp-") || vendor.key_prefix_hints[0];
    if (primaryHint) return `${primaryHint}...`;
  }
  if (vendor?.id === "typesafe") return "输入 TypeSafe API Key";
  if (vendor?.id === "one_api") return "输入本机 One API 令牌";
  if (vendor?.is_local) return "本机免密可留空；如需 Token 再填";
  return protoInfo?.keyPlaceholder || "sk-...";
}

function emptyProviderDraft(protocol = "openrouter") {
  const info = aiProtocolInfo(protocol) || AI_PROVIDER_PROTOCOLS[0];
  const gatewayPreset = info.id === "local_gateway" ? "ollama" : "";
  const vr = defaultVendorAndRegionForProtocol(info.id, gatewayPreset);
  return {
    id: "",
    name: "",
    name_auto: false,
    vendor_id: vr.vendor_id,
    region_id: vr.region_id,
    protocol: info.id,
    gateway_preset: gatewayPreset,
    enabled: true,
    base_url: info.defaultBaseUrl,
    key_requirement: info.allowsOptionalKey ? "optional" : "required",
    api_key: "",
    key_action: "keep",
  };
}

function draftFromProvider(provider) {
  return {
    id: provider.id,
    name: provider.name || "",
    name_auto: false,
    vendor_id: provider.vendor_id || "",
    region_id: provider.region_id || "",
    protocol: provider.protocol || "openrouter",
    gateway_preset: provider.gateway_preset || (provider.protocol === "local_gateway" ? "custom_loopback" : ""),
    enabled: Boolean(provider.enabled),
    base_url: provider.base_url || "",
    key_requirement: provider.key_requirement || "required",
    api_key: "",
    key_action: "keep",
  };
}

function slotDraftFromBinding(binding) {
  if (binding?.mode === "registry_ref") {
    return {
      mode: "registry_ref",
      provider_id: binding.provider_id || "",
      model_id: binding.model_id || "",
      edit_model_id: binding.extras?.edit_model_id || "",
      image_dialect: binding.extras?.image_dialect || "auto",
      voice: binding.extras?.voice || "",
      speed: binding.extras?.speed != null ? String(binding.extras.speed) : "",
      prompt_text: binding.extras?.prompt_text || "",
      fallback_provider_id: binding.fallback?.provider_id || "",
      fallback_model_id: binding.fallback?.model_id || "",
      fallback_cloud_egress_confirmed: Boolean(binding.fallback?.cloud_egress_confirmed),
    };
  }
  return {
    mode: "legacy_standalone",
    provider_id: "",
    model_id: "",
    edit_model_id: "",
    image_dialect: "auto",
    voice: "",
    speed: "",
    prompt_text: "",
    fallback_provider_id: "",
    fallback_model_id: "",
    fallback_cloud_egress_confirmed: false,
  };
}

function nextModelForVoiceProtocolSwitch(slotId, prevProtocol, nextProtocol, curModel) {
  const trimmed = String(curModel || "").trim();
  const voiceSpecial = new Set(["edge_tts", "doubao_ws", "gpt_sovits"]);
  if (slotId === "voice_tts") {
    if (nextProtocol === "edge_tts") {
      return !trimmed || prevProtocol !== "edge_tts" ? "edge-tts" : null;
    }
    if (nextProtocol === "gpt_sovits") {
      return !trimmed || (prevProtocol !== "gpt_sovits" && trimmed !== "gpt-sovits" && trimmed !== "indextts")
        ? "gpt-sovits"
        : null;
    }
    if (nextProtocol === "doubao_ws") {
      return !trimmed || prevProtocol !== "doubao_ws" ? "seed-tts-2.0" : null;
    }
    if (voiceSpecial.has(prevProtocol)) {
      return "";
    }
  }
  if (slotId === "voice_asr") {
    if (nextProtocol === "doubao_ws") {
      return !trimmed || prevProtocol !== "doubao_ws" ? "volc.bigasr.sauc.duration" : null;
    }
    if (prevProtocol === "doubao_ws") {
      return "";
    }
  }
  return null;
}

const CATALOG_PAGE_SIZE = 50;

function providerEditFingerprint(provider) {
  if (!provider) return "";
  return JSON.stringify({
    name: provider.name || "",
    vendor_id: provider.vendor_id || null,
    region_id: provider.region_id || null,
    protocol: provider.protocol || "",
    gateway_preset: provider.gateway_preset || "",
    enabled: Boolean(provider.enabled),
    base_url: provider.base_url || "",
    key_requirement: provider.key_requirement || "",
    has_key: Boolean(provider.has_key),
    key_revision: Number(provider.key_revision || 0),
    binding_scope: provider.binding_scope || null,
  });
}

function providerStatusView(provider) {
  if (!provider?.enabled) return { tone: "off", label: "已停用" };
  if (!provider.has_key && provider.key_requirement !== "optional") return { tone: "warn", label: "缺密钥" };
  if (provider.has_key) return { tone: "ok", label: "已存密钥" };
  return { tone: "ok", label: "免密可用" };
}

function slotSummaryView(binding, providers, slotId = "", drawMasterDisabled = false, catalog = null) {
  if (!binding || binding.mode !== "registry_ref") {
    return { text: "沿用老设置", warn: false };
  }
  const prov = selectProviderById(providers, binding.provider_id);
  const provName = prov?.name || binding.provider_id || "未知账号";
  const modelText = binding.model_id ? ` · ${binding.model_id}` : "";
  const fbText = binding.fallback?.model_id ? ` · 备用 ${binding.fallback.model_id}` : "";
  if (!prov) return { text: `账号已删除（${binding.provider_id || "—"}）`, warn: true };
  if (slotId && !isProviderAllowedForSlot(slotId, prov, catalog)) {
    const reason = slotId === "voice_asr" && prov.protocol === "dashscope"
      ? "百炼无 /audio/transcriptions 接口，请改用 OpenAI 兼容或本地识别"
      : "不支持此协议，请重选";
    return { text: `${provName}${modelText}（${reason}）`, warn: true };
  }
  if (!prov.enabled) return { text: `${provName}${modelText}（账号已停用）`, warn: true };
  if (!prov.has_key && prov.key_requirement !== "optional") {
    return { text: `${provName}${modelText}（缺少密钥）`, warn: true };
  }
  if (drawMasterDisabled && (slotId === "draw_image" || slotId === "draw_text")) {
    return { text: `${provName}${modelText}${fbText} · 已绑定（待开启 AI 生图总开关）`, warn: true };
  }
  return { text: `${provName}${modelText}${fbText}`, warn: false };
}

/** 统一模型账号与功能分配面板（桌面主窗口独占；单项增量提交，保持与后端 DTO 严格一致）。 */
export function AiProviderRegistryPanel({
  canEdit,
  onRegistryChanged,
  drawAiStatus = null,
  onEnableDrawAi = undefined,
  initialView = "accounts",
  initialFocusSlot = "",
  launchNonce = 0,
}) {
  const [snapshot, setSnapshot] = useState(null);
  const [catalog, setCatalog] = useState(() => peekAiCatalogCache());
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState("");
  const [message, setMessage] = useState("");
  const [errorMsg, setErrorMsg] = useState("");

  // 两栏视图：我的账号 / 功能模型分配
  const [activeView, setActiveView] = useState(initialView === "slots" ? "slots" : "accounts");
  const [expandedSlotId, setExpandedSlotId] = useState(initialFocusSlot || "");
  const [moreMenuProviderId, setMoreMenuProviderId] = useState("");
  const [maintenanceOpen, setMaintenanceOpen] = useState(false);
  const [expandedModelCapsId, setExpandedModelCapsId] = useState("");

  // 新建供应商 3 入口状态（选厂商 / 只粘 Key / 只粘地址）与保存后兼容槽位一键跳转提示
  const [entryMode, setEntryMode] = useState("vendor");
  const [keyOnlyInput, setKeyOnlyInput] = useState("");
  const [keyCustomUrlOpen, setKeyCustomUrlOpen] = useState(false);
  const [keyInlineUrl, setKeyInlineUrl] = useState("");
  const [urlOnlyInput, setUrlOnlyInput] = useState("");
  const [postSaveGuide, setPostSaveGuide] = useState(null);

  // 供应商新建 / 编辑表单（I4：打开表单时固定基准修订号与目标指纹，防止借用新版本覆盖他人修改）
  const [editingId, setEditingId] = useState(null); // null=关闭, "new"=新建, "<id>"=编辑
  const [draft, setDraft] = useState(() => emptyProviderDraft());
  const [editingBaseRevision, setEditingBaseRevision] = useState(0);
  const [editingTargetFingerprint, setEditingTargetFingerprint] = useState("");
  const [editingStaleNotice, setEditingStaleNotice] = useState(false);
  const editingMetaRef = useRef({ id: null, fingerprint: "" });
  editingMetaRef.current = { id: editingId, fingerprint: editingTargetFingerprint };

  // 展开查看模型目录的供应商 id（支持搜索与分页）
  const [catalogProviderId, setCatalogProviderId] = useState("");
  const [catalogSearch, setCatalogSearch] = useState("");
  const [catalogPage, setCatalogPage] = useState(1);
  const [manualModelId, setManualModelId] = useState("");
  const [manualModelCaps, setManualModelCaps] = useState(["chat"]);

  // 槽位编辑草稿与未保存脏标记（防止 pending 后台轮询覆盖用户输入，并实时显示琥珀圆点）
  const [slotDrafts, setSlotDrafts] = useState({});
  const dirtySlotIdsRef = useRef(new Set());
  const [dirtySlotList, setDirtySlotList] = useState([]);

  // 旧配置两步导入向导
  const [importPreview, setImportPreview] = useState(null);
  const [selectedCandidateIds, setSelectedCandidateIds] = useState([]);
  const [importIdempotencyKey, setImportIdempotencyKey] = useState("");
  const [importSnapshotDrifted, setImportSnapshotDrifted] = useState(false);
  const [voiceSyncTimedOut, setVoiceSyncTimedOut] = useState(false);
  const [voiceSyncPollEpoch, setVoiceSyncPollEpoch] = useState(0);

  const syncDirtyState = useCallback(() => {
    setDirtySlotList([...dirtySlotIdsRef.current]);
  }, []);

  useEffect(() => {
    if (!launchNonce) return;
    setActiveView(initialView === "slots" ? "slots" : "accounts");
    if (initialFocusSlot) {
      setExpandedSlotId(initialFocusSlot);
      window.setTimeout(() => {
        document.getElementById(`ai-slot-card-${initialFocusSlot}`)?.scrollIntoView?.({ block: "nearest" });
      }, 60);
    }
  }, [initialFocusSlot, initialView, launchNonce]);

  const syncSlotDrafts = useCallback((snap, { preserveDirty = false } = {}) => {
    const slots = snap?.slots || {};
    const next = {};
    for (const def of AI_SLOT_DEFS) {
      if (def.phaseLocked) continue;
      next[def.id] = slotDraftFromBinding(slots[def.id]);
    }
    if (!preserveDirty) {
      dirtySlotIdsRef.current.clear();
      syncDirtyState();
      setSlotDrafts(next);
      return;
    }
    setSlotDrafts((prev) => {
      const merged = { ...next };
      for (const slotId of dirtySlotIdsRef.current) {
        if (Object.prototype.hasOwnProperty.call(prev, slotId)) {
          merged[slotId] = prev[slotId];
        }
      }
      return merged;
    });
  }, [syncDirtyState]);

  const loadSnapshot = useCallback(async ({ silent = false, syncDrafts = "all" } = {}) => {
    if (!canEdit) return null;
    if (!silent) setLoading(true);
    const res = await fetchAiProviders();
    if (!silent) setLoading(false);
    if (!res.ok || !res.data?.success) {
      setErrorMsg(`读取账号与模型失败：${aiProviderErrorMessage(res)}`);
      return null;
    }
    const snap = res.data.result;
    setSnapshot(snap);
    if (syncDrafts === "all") {
      syncSlotDrafts(snap, { preserveDirty: false });
    } else if (syncDrafts === "preserveDirty") {
      syncSlotDrafts(snap, { preserveDirty: true });
    }
    const meta = editingMetaRef.current;
    if (meta.id && meta.id !== "new") {
      const latestTarget = selectProviderById(snap?.providers, meta.id);
      if (!latestTarget || providerEditFingerprint(latestTarget) !== meta.fingerprint) {
        setEditingStaleNotice(true);
      }
    }
    return snap;
  }, [canEdit, syncSlotDrafts]);

  useEffect(() => {
    if (!canEdit) return undefined;
    void loadSnapshot();
    let cancelled = false;
    void fetchAiCatalog().then((loaded) => {
      if (!cancelled && loaded) {
        setCatalog(loaded);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [canEdit, loadSnapshot]);

  useEffect(() => {
    if (!canEdit || snapshot?.voice_sync?.applied_mode !== "pending") {
      setVoiceSyncTimedOut(false);
      return undefined;
    }
    let cancelled = false;
    let timerId = null;
    const startedAt = Date.now();
    const MAX_PENDING_MS = 60_000;
    const poll = async () => {
      if (cancelled) return;
      if (Date.now() - startedAt >= MAX_PENDING_MS) {
        setVoiceSyncTimedOut(true);
        return;
      }
      const fresh = await loadSnapshot({ silent: true, syncDrafts: false });
      if (cancelled) return;
      if (fresh && fresh?.voice_sync?.applied_mode !== "pending") {
        syncSlotDrafts(fresh, { preserveDirty: true });
        return;
      }
      if (Date.now() - startedAt >= MAX_PENDING_MS) {
        setVoiceSyncTimedOut(true);
        return;
      }
      timerId = window.setTimeout(() => {
        void poll();
      }, 800);
    };
    timerId = window.setTimeout(() => {
      void poll();
    }, 800);
    return () => {
      cancelled = true;
      if (timerId != null) window.clearTimeout(timerId);
    };
  }, [
    canEdit,
    snapshot?.voice_sync?.applied_mode,
    snapshot?.voice_sync?.saved_registry_revision,
    voiceSyncPollEpoch,
    loadSnapshot,
    syncSlotDrafts,
  ]);

  if (!canEdit) {
    return (
      <div className="ai-registry-panel" id="ai-provider-registry-readonly">
        <p className="draw-ai-muted">统一账号与模型只能在电脑端主窗口里管理。</p>
      </div>
    );
  }

  const effectiveCatalog = catalog || FALLBACK_AI_CATALOG;
  const vendorPicks = buildCatalogVendorPicks(effectiveCatalog);
  const providers = Array.isArray(snapshot?.providers) ? snapshot.providers : [];
  const revision = Number.isInteger(snapshot?.registry_revision) ? snapshot.registry_revision : 0;
  const editingExisting = editingId && editingId !== "new" ? selectProviderById(providers, editingId) : null;
  const scopeChanged = Boolean(editingExisting && providerScopeMayHaveChanged(editingExisting, draft));
  const requiresKeyResetOnScopeChange = Boolean(
    editingExisting?.has_key && scopeChanged && draft.key_action === "keep",
  );
  const protoInfo = aiProtocolInfo(draft.protocol) || AI_PROVIDER_PROTOCOLS[0];
  const selectedVendorSpec = findCatalogVendor(effectiveCatalog, draft.vendor_id);
  const keyPlaceholder = resolveKeyPlaceholder(selectedVendorSpec, protoInfo, draft.region_id);
  const dashscopeSuggestion = editingId ? suggestDashscopeProtocolForDraft(draft) : null;
  const drawMasterDisabled = Boolean(drawAiStatus?.settings != null && !drawAiStatus.settings.enabled);
  const anyDrawSlotBound = Boolean(
    snapshot?.slots?.draw_image?.mode === "registry_ref"
    || snapshot?.slots?.draw_text?.mode === "registry_ref",
  );
  const dirtySlotSet = new Set(dirtySlotList);

  const handleConflictOrError = async (res, prefix) => {
    if (isRegistryConflict(res)) {
      const freshSnap = await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
      const meta = editingMetaRef.current;
      const freshRev = Number.isInteger(freshSnap?.registry_revision) ? freshSnap.registry_revision : null;
      if (freshRev != null && meta.id) {
        if (meta.id === "new") {
          setEditingBaseRevision(freshRev);
          setErrorMsg("配置已被其他操作更新，已同步最新内容，请核对后再次点击保存。");
          return;
        }
        const latestTarget = selectProviderById(freshSnap?.providers, meta.id);
        if (latestTarget && providerEditFingerprint(latestTarget) === meta.fingerprint) {
          setEditingBaseRevision(freshRev);
          setErrorMsg("其他项已更新，当前编辑的账号未变动，请再次点击保存确认。");
          return;
        }
      }
      setErrorMsg("配置已在另一窗口被更新，已为您刷新最新内容，请核对后再试。");
      return;
    }
    setErrorMsg(`${prefix}：${aiProviderErrorMessage(res)}`);
  };

  const run = async (tag, fn) => {
    setBusy(tag);
    setErrorMsg("");
    setMessage("");
    try {
      await fn();
    } finally {
      setBusy("");
    }
  };

  const clearTransientEntryInputs = () => {
    setKeyOnlyInput("");
    setKeyCustomUrlOpen(false);
    setKeyInlineUrl("");
    setUrlOnlyInput("");
  };

  const closeProviderForm = () => {
    clearTransientEntryInputs();
    setEntryMode("vendor");
    setEditingId(null);
    setEditingStaleNotice(false);
    setDraft(emptyProviderDraft("openrouter"));
    setErrorMsg("");
  };

  const openCreateForm = () => {
    setActiveView("accounts");
    setEditingId("new");
    setEntryMode("vendor");
    clearTransientEntryInputs();
    setPostSaveGuide(null);
    setEditingBaseRevision(revision);
    setEditingTargetFingerprint("");
    setEditingStaleNotice(false);
    setMoreMenuProviderId("");
    setDraft(emptyProviderDraft("openrouter"));
    setErrorMsg("");
    setMessage("");
  };

  const openEditForm = (provider) => {
    setActiveView("accounts");
    setEditingId(provider.id);
    setEntryMode("vendor");
    clearTransientEntryInputs();
    setPostSaveGuide(null);
    setEditingBaseRevision(revision);
    setEditingTargetFingerprint(providerEditFingerprint(provider));
    setEditingStaleNotice(false);
    setMoreMenuProviderId("");
    setDraft(draftFromProvider(provider));
    setErrorMsg("");
    setMessage("");
  };

  const reloadEditingDraft = () => {
    if (!editingExisting) {
      setEditingId(null);
      setEditingStaleNotice(false);
      return;
    }
    openEditForm(editingExisting);
  };

  const applyVendorSelection = (vendorId, { preserveKey = "", preferredRegionId = "" } = {}) => {
    const vendor = findCatalogVendor(effectiveCatalog, vendorId);
    const pickMeta = QUICK_VENDOR_PICKS.find((item) => item.id === vendorId);
    const protocol = vendor?.legacy_protocol || "openai_compat";
    const info = aiProtocolInfo(protocol) || AI_PROVIDER_PROTOCOLS[0];
    const regions = Array.isArray(vendor?.regions) ? vendor.regions : [];
    const targetRegion = (preferredRegionId && regions.find((r) => r.id === preferredRegionId)) || regions[0] || null;
    const regionId = targetRegion?.id || "";
    const gatewayPreset = protocol === "local_gateway"
      ? (vendor?.gateway_preset || "custom_loopback")
      : "";
    const presetInfo = gatewayPreset ? localGatewayPresetInfo(gatewayPreset) : null;
    const baseUrl = vendor
      ? pickVendorDefaultBaseUrl(vendor, regionId)
      : info.defaultBaseUrl;
    const isKeylessProto = protocolIsKeyless(info.id);
    const keyReq = isKeylessProto
      ? "optional"
      : info.allowsOptionalKey
        ? (presetInfo ? presetInfo.defaultKeyRequirement : "optional")
        : "required";

    setDraft((prev) => {
      const shouldFillName = !prev.name.trim() || prev.name_auto;
      const nextAutoName = pickMeta ? pickMeta.defaultName : (vendor?.name || "");
      return {
        ...prev,
        name: shouldFillName ? nextAutoName : prev.name,
        name_auto: shouldFillName && Boolean(nextAutoName),
        vendor_id: vendor ? vendor.id : "custom_openai_compat",
        region_id: regionId,
        protocol: info.id,
        gateway_preset: gatewayPreset,
        base_url: baseUrl,
        key_requirement: keyReq,
        api_key: isKeylessProto ? "" : preserveKey,
      };
    });
    setErrorMsg("");
  };

  const updateDraftRegion = (nextRegionId) => {
    const vendor = findCatalogVendor(effectiveCatalog, draft.vendor_id);
    if (!vendor) return;
    const nextUrl = pickVendorDefaultBaseUrl(vendor, nextRegionId);
    setDraft((prev) => {
      let sameOrigin = false;
      if (nextUrl && prev.base_url.trim()) {
        try {
          sameOrigin = new URL(nextUrl).origin === new URL(prev.base_url.trim()).origin;
        } catch {
          sameOrigin = false;
        }
      }
      return {
        ...prev,
        region_id: nextRegionId,
        base_url: nextUrl || prev.base_url,
        api_key: sameOrigin ? prev.api_key : "",
      };
    });
  };

  const confirmVendorFromKey = (vendorId) => {
    const trimmedKey = keyOnlyInput.trim();
    const preferredRegionId = vendorId === "dashscope" && trimmedKey.startsWith("sk-sp-")
      ? "token_plan"
      : "";
    const vendor = findCatalogVendor(effectiveCatalog, vendorId);
    const defaultUrl = vendor ? pickVendorDefaultBaseUrl(vendor, preferredRegionId) : "";
    if (!defaultUrl) {
      setKeyCustomUrlOpen(true);
      setErrorMsg("");
      return;
    }
    applyVendorSelection(vendorId, { preserveKey: trimmedKey, preferredRegionId });
    clearTransientEntryInputs();
    setEntryMode("vendor");
  };

  const confirmCustomUrlAndKey = () => {
    const trimmedKey = keyOnlyInput.trim();
    const analysis = analyzePastedProviderUrl(effectiveCatalog, keyInlineUrl);
    if (!analysis.ok) return;
    setDraft((prev) => {
      const shouldFillName = !prev.name.trim() || prev.name_auto;
      const pickMeta = QUICK_VENDOR_PICKS.find((item) => item.id === analysis.vendor_id);
      const nextAutoName = pickMeta?.defaultName || analysis.suggested_name || "";
      return {
        ...prev,
        name: shouldFillName ? nextAutoName : prev.name,
        name_auto: shouldFillName && Boolean(nextAutoName),
        vendor_id: analysis.vendor_id || "custom_openai_compat",
        region_id: analysis.region_id || "",
        protocol: analysis.protocol,
        gateway_preset: analysis.gateway_preset || "",
        base_url: analysis.base_url,
        key_requirement: analysis.key_requirement || "required",
        api_key: trimmedKey,
      };
    });
    clearTransientEntryInputs();
    setEntryMode("vendor");
    setErrorMsg("");
  };

  const applyAnalyzedUrlToDraft = (analysis) => {
    if (!analysis?.ok) return;
    setDraft((prev) => {
      const shouldFillName = !prev.name.trim() || prev.name_auto;
      const pickMeta = QUICK_VENDOR_PICKS.find((item) => item.id === analysis.vendor_id);
      const nextAutoName = pickMeta?.defaultName || analysis.suggested_name || "";
      return {
        ...prev,
        name: shouldFillName ? nextAutoName : prev.name,
        name_auto: shouldFillName && Boolean(nextAutoName),
        vendor_id: analysis.vendor_id || "",
        region_id: analysis.region_id || "",
        protocol: analysis.protocol,
        gateway_preset: analysis.gateway_preset || "",
        base_url: analysis.base_url,
        key_requirement: analysis.key_requirement || "required",
        api_key: "",
      };
    });
    setUrlOnlyInput("");
    setEntryMode("vendor");
    setErrorMsg("");
  };

  const updateDraftProtocol = (nextProtocol) => {
    const info = aiProtocolInfo(nextProtocol) || AI_PROVIDER_PROTOCOLS[0];
    setDraft((prev) => {
      const prevInfo = aiProtocolInfo(prev.protocol);
      const prevVendor = findCatalogVendor(effectiveCatalog, prev.vendor_id);
      const prevVendorDefaultUrl = prevVendor ? pickVendorDefaultBaseUrl(prevVendor, prev.region_id) : "";
      const shouldReplaceDefaultUrl =
        editingId === "new"
        || (prevInfo && prev.base_url.trim() === prevInfo.defaultBaseUrl)
        || (prevVendorDefaultUrl && prev.base_url.trim() === prevVendorDefaultUrl);
      const nextGatewayPreset = info.id === "local_gateway" ? (prev.gateway_preset || "ollama") : "";
      const vr = editingId === "new"
        ? defaultVendorAndRegionForProtocol(info.id, nextGatewayPreset)
        : { vendor_id: "", region_id: "" };
      const nextVendor = vr.vendor_id ? findCatalogVendor(effectiveCatalog, vr.vendor_id) : null;
      const nextDefaultUrl = (nextVendor && pickVendorDefaultBaseUrl(nextVendor, vr.region_id)) || info.defaultBaseUrl;
      const isKeylessProto = protocolIsKeyless(info.id);
      return {
        ...prev,
        vendor_id: vr.vendor_id,
        region_id: vr.region_id,
        protocol: info.id,
        gateway_preset: nextGatewayPreset,
        base_url: shouldReplaceDefaultUrl ? nextDefaultUrl : prev.base_url,
        key_requirement: isKeylessProto
          ? "optional"
          : info.allowsOptionalKey
            ? (editingId === "new" ? "optional" : prev.key_requirement)
            : "required",
        api_key: "",
        key_action: editingExisting?.has_key
          ? (isKeylessProto ? "clear" : "set")
          : prev.key_action,
      };
    });
  };

  const updateGatewayPreset = (presetId) => {
    const preset = localGatewayPresetInfo(presetId);
    setDraft((prev) => ({
      ...prev,
      vendor_id: editingId === "new" ? presetId : "",
      region_id: editingId === "new" ? "loopback" : "",
      gateway_preset: presetId,
      base_url: editingId === "new" && preset ? preset.defaultBaseUrl : prev.base_url,
      key_requirement: editingId === "new" && preset ? preset.defaultKeyRequirement : prev.key_requirement,
      api_key: "",
    }));
  };

  const updateDraftBaseUrl = (nextUrl) => {
    setDraft((prev) => {
      const hit = matchVendorByUrl(effectiveCatalog, nextUrl);
      let nextVendorId = prev.vendor_id;
      let nextRegionId = prev.region_id;
      if (editingId !== "new") {
        nextVendorId = "";
        nextRegionId = "";
      } else if (hit && hit.vendor.legacy_protocol === prev.protocol) {
        nextVendorId = hit.vendor.id;
        nextRegionId = hit.region?.id || "";
      } else if (prev.protocol === "openai_compat") {
        nextVendorId = "custom_openai_compat";
        nextRegionId = "";
      } else {
        nextRegionId = "";
      }
      return {
        ...prev,
        vendor_id: nextVendorId,
        region_id: nextRegionId,
        base_url: nextUrl,
        api_key: "",
      };
    });
  };

  const updateDraftKeyAction = (nextAction) => {
    setDraft((prev) => ({
      ...prev,
      key_action: nextAction,
      api_key: nextAction === "set" ? prev.api_key : "",
      key_requirement: nextAction === "clear" && protoInfo.allowsOptionalKey
        ? "optional"
        : prev.key_requirement,
    }));
  };

  const saveProvider = () => run("save-provider", async () => {
    const name = draft.name.trim();
    const baseUrl = draft.base_url.trim();
    if (!name) {
      setErrorMsg("请填写账号名称");
      return;
    }
    if (!baseUrl) {
      setErrorMsg("请填写接口地址");
      return;
    }
    if (draft.protocol === "typesafe" && !isTypeSafeHttpsUrl(baseUrl)) {
      setErrorMsg("TypeSafe 官方直连地址须为 https://api.typesafe.ai/v1（仅支持官方 HTTPS 443 端口）");
      return;
    }
    const isKeylessProto = protocolIsKeyless(draft.protocol);
    const keyReq = isKeylessProto
      ? "optional"
      : (protoInfo.allowsOptionalKey ? draft.key_requirement : "required");
    const gatewayPreset = draft.protocol === "local_gateway" ? (draft.gateway_preset || "custom_loopback") : null;
    const validVendor = findCatalogVendor(effectiveCatalog, draft.vendor_id);
    const urlHit = matchVendorByUrl(effectiveCatalog, baseUrl);
    let resolvedVendorId = "";
    let resolvedRegionId = "";
    if (validVendor && validVendor.legacy_protocol === draft.protocol && !(editingExisting && scopeChanged)) {
      const vendorHasRegions = Array.isArray(validVendor.regions) && validVendor.regions.length > 0;
      if (!vendorHasRegions) {
        resolvedVendorId = validVendor.id;
      } else if (urlHit && urlHit.vendor.id === validVendor.id) {
        resolvedVendorId = validVendor.id;
        resolvedRegionId = validVendor.regions.some((r) => r.id === draft.region_id) && urlHit.region?.id === draft.region_id
          ? draft.region_id
          : (urlHit.region?.id || "");
      } else if (draft.protocol === "dashscope") {
        resolvedVendorId = "dashscope";
      }
    }

    if (editingId === "new") {
      const apiKey = isKeylessProto ? "" : draft.api_key.trim();
      if (keyReq === "required" && !apiKey) {
        setErrorMsg("请填写 API Key");
        return;
      }
      const res = await createAiProvider({
        name,
        protocol: draft.protocol,
        gateway_preset: gatewayPreset,
        enabled: draft.enabled,
        base_url: baseUrl,
        key_requirement: keyReq,
        api_key: apiKey || null,
        ...(resolvedVendorId ? { vendor_id: resolvedVendorId } : {}),
        ...(resolvedVendorId && resolvedRegionId ? { region_id: resolvedRegionId } : {}),
        expected_registry_revision: editingBaseRevision,
      });
      if (!res.ok || !res.data?.success) {
        await handleConflictOrError(res, "新增账号失败");
        return;
      }
      const createdProv = res.data?.result?.data || null;
      const compatSlots = draft.enabled
        ? compatibleSlotsForVendor(
          effectiveCatalog,
          createdProv?.vendor_id || resolvedVendorId,
          createdProv?.protocol || draft.protocol,
        )
        : [];
      setEditingId(null);
      setEditingStaleNotice(false);
      clearTransientEntryInputs();
      setMessage(`已新增账号「${name}」`);
      setPostSaveGuide(
        createdProv?.id && compatSlots.length > 0
          ? {
            providerId: createdProv.id,
            providerName: name,
            protocol: createdProv.protocol || draft.protocol,
            slots: compatSlots,
          }
          : null,
      );
      await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
      onRegistryChanged?.();
      return;
    }

    if (editingStaleNotice) {
      setErrorMsg("该账号已被其他操作更新，请先点击「重新载入最新内容」核对后再保存。");
      return;
    }

    // 严格按当前 key_action 构造请求，绝不依据残留 draft.api_key 推断覆盖用户选择
    let keyActionObj;
    if (isKeylessProto) {
      keyActionObj = editingExisting?.has_key ? { action: "clear" } : { action: "keep" };
    } else if (draft.key_action === "clear") {
      keyActionObj = { action: "clear" };
    } else if (draft.key_action === "set") {
      const apiKey = draft.api_key.trim();
      if (!apiKey) {
        setErrorMsg("已选择更换密钥，请填写新 API Key");
        return;
      }
      keyActionObj = { action: "set", value: apiKey };
    } else {
      if (requiresKeyResetOnScopeChange) {
        setErrorMsg("修改服务类型或地址时不能沿用旧密钥，请填写新密钥或改选清空密钥");
        return;
      }
      keyActionObj = { action: "keep" };
    }

    const res = await updateAiProvider(editingId, {
      name,
      protocol: draft.protocol,
      gateway_preset: gatewayPreset,
      enabled: draft.enabled,
      base_url: baseUrl,
      key_requirement: keyReq,
      key_action: keyActionObj,
      ...(resolvedVendorId ? { vendor_id: resolvedVendorId } : {}),
      ...(resolvedVendorId && resolvedRegionId ? { region_id: resolvedRegionId } : {}),
      expected_registry_revision: editingBaseRevision,
    });
    if (!res.ok || !res.data?.success) {
      await handleConflictOrError(res, "保存账号失败");
      return;
    }
    const updatedProv = res.data?.result?.data || null;
    const compatSlots = draft.enabled
      ? compatibleSlotsForVendor(
        effectiveCatalog,
        updatedProv?.vendor_id || resolvedVendorId,
        updatedProv?.protocol || draft.protocol,
      )
      : [];
    setEditingId(null);
    setEditingStaleNotice(false);
    clearTransientEntryInputs();
    setMessage(`已保存账号「${name}」`);
    setPostSaveGuide(
      compatSlots.length > 0
        ? {
          providerId: updatedProv?.id || editingId,
          providerName: name,
          protocol: updatedProv?.protocol || draft.protocol,
          slots: compatSlots,
        }
        : null,
    );
    await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
    onRegistryChanged?.();
  });

  const testDraftConnection = () => run("test-draft", async () => {
    if (!protocolSupportsHttpTest(draft.protocol)) {
      setErrorMsg("该协议不支持 HTTP 测试连接，保存后读取内置预设并绑定到语音功能即可试听验证");
      return;
    }
    const baseUrl = draft.base_url.trim();
    if (draft.protocol === "typesafe" && !isTypeSafeHttpsUrl(baseUrl)) {
      setErrorMsg("TypeSafe 官方直连地址须为 https://api.typesafe.ai/v1（仅支持官方 HTTPS 443 端口）");
      return;
    }
    const keyReq = protocolIsKeyless(draft.protocol)
      ? "optional"
      : (protoInfo.allowsOptionalKey ? draft.key_requirement : "required");
    // 编辑已有账号且未处于「填写新密钥」模式时，绝不携带隐藏的 draft.api_key 外发
    const draftKey = !protocolIsKeyless(draft.protocol) && (editingId === "new" || draft.key_action === "set")
      ? (draft.api_key.trim() || null)
      : null;
    const res = await testAiProvider({
      draft: {
        protocol: draft.protocol,
        gateway_preset: draft.protocol === "local_gateway" ? (draft.gateway_preset || "custom_loopback") : null,
        base_url: baseUrl,
        key_requirement: keyReq,
        api_key: draftKey,
      },
    });
    if (!res.ok || !res.data?.success) {
      setErrorMsg(aiProviderErrorMessage(res));
      return;
    }
    const r = res.data.result || {};
    setMessage(`${r.message || "连接正常"}（${r.elapsed_ms ?? 0} ms）`);
  });

  const testSavedProvider = (provider) => run(`test-${provider.id}`, async () => {
    if (!protocolSupportsHttpTest(provider.protocol)) {
      setErrorMsg(`「${provider.name}」不支持 HTTP 测试连接`);
      return;
    }
    const res = await testAiProvider({ provider_id: provider.id });
    if (!res.ok || !res.data?.success) {
      setErrorMsg(`测试「${provider.name}」失败：${aiProviderErrorMessage(res)}`);
      return;
    }
    const r = res.data.result || {};
    setMessage(`「${provider.name}」${r.message || "连接正常"}（${r.elapsed_ms ?? 0} ms）`);
  });

  const toggleProviderEnabled = (provider) => run(`toggle-${provider.id}`, async () => {
    const nextEnabled = !provider.enabled;
    const res = await updateAiProvider(provider.id, {
      name: provider.name,
      protocol: provider.protocol,
      gateway_preset: provider.gateway_preset ?? null,
      enabled: nextEnabled,
      base_url: provider.base_url,
      key_requirement: provider.key_requirement,
      key_action: { action: "keep" },
      expected_registry_revision: revision,
    });
    if (!res.ok || !res.data?.success) {
      await handleConflictOrError(res, nextEnabled ? "启用失败" : "停用失败");
      return;
    }
    setMessage(`已${nextEnabled ? "启用" : "停用"}账号「${provider.name}」`);
    await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
    onRegistryChanged?.();
  });

  const removeProvider = async (provider) => {
    const ok = await showConfirm(
      `确认删除账号「${provider.name}」及其保存的密钥吗？如果仍有功能正在使用它，系统会阻止删除。`,
      { title: "删除账号", tone: "danger", confirmText: "删除", cancelText: "取消" },
    );
    if (!ok) return;
    await run(`del-${provider.id}`, async () => {
      const res = await deleteAiProvider(provider.id, revision);
      if (!res.ok || !res.data?.success) {
        await handleConflictOrError(res, "删除账号失败");
        return;
      }
      if (catalogProviderId === provider.id) setCatalogProviderId("");
      if (editingId === provider.id) setEditingId(null);
      if (moreMenuProviderId === provider.id) setMoreMenuProviderId("");
      setMessage(`已删除账号「${provider.name}」`);
      await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
      onRegistryChanged?.();
    });
  };

  const refreshModels = (provider) => run(`refresh-${provider.id}`, async () => {
    const res = await refreshAiProviderModels(provider.id);
    if (!res.ok || !res.data?.success) {
      await handleConflictOrError(res, "刷新模型列表失败");
      return;
    }
    const r = res.data.result || {};
    setCatalogProviderId(provider.id);
    setCatalogSearch("");
    setCatalogPage(1);
    if (provider.protocol === "edge_tts" || provider.protocol === "gpt_sovits" || provider.protocol === "doubao_ws") {
      setManualModelCaps(["tts"]);
    }
    setMessage(
      protocolUsesStaticModelPresets(provider.protocol)
        ? `「${provider.name}」已读取 ${r.discovered_count ?? 0} 个内置预设模型`
        : `「${provider.name}」已刷新 ${r.discovered_count ?? 0} 个模型${r.partial_refresh ? "（仅拉取到部分页面，原有模型已保留）" : ""}`,
    );
    await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
  });

  const addManualModel = (provider) => run("add-model", async () => {
    const mid = manualModelId.trim();
    if (!mid) {
      setErrorMsg("请先填写模型 ID");
      return;
    }
    if (provider.protocol === "typesafe") {
      const modelErr = jevModelError(mid, TYPESAFE_SYSTEMONE_URL);
      if (modelErr) {
        setErrorMsg(modelErr);
        return;
      }
    }
    const res = await upsertAiProviderModel(provider.id, mid, {
      display_name: null,
      capability_overrides:
        provider.protocol === "typesafe"
          ? []
          : (manualModelCaps.length ? [...manualModelCaps] : ["chat"]),
      expected_registry_revision: revision,
    });
    if (!res.ok || !res.data?.success) {
      await handleConflictOrError(res, "添加模型失败");
      return;
    }
    setManualModelId("");
    setMessage(`已为「${provider.name}」添加模型 ${mid}`);
    await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
  });

  const toggleModelCapabilityOverride = (provider, model, cap) => run(`cap-${model.id}-${cap}`, async () => {
    const current = new Set(effectiveModelCapabilities(model));
    if (current.has(cap)) current.delete(cap);
    else current.add(cap);
    const nextOverrides = AI_CAPABILITY_KEYS.filter((k) => current.has(k));

    const res = await upsertAiProviderModel(provider.id, model.id, {
      display_name: model.display_name ?? null,
      capability_overrides: nextOverrides,
      expected_registry_revision: revision,
    });
    if (!res.ok || !res.data?.success) {
      await handleConflictOrError(res, "更新能力标签失败");
      return;
    }
    await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
  });

  const resetModelCapabilityOverride = (provider, model) => run(`cap-reset-${model.id}`, async () => {
    const res = await upsertAiProviderModel(provider.id, model.id, {
      display_name: model.display_name ?? null,
      capability_overrides: null,
      expected_registry_revision: revision,
    });
    if (!res.ok || !res.data?.success) {
      await handleConflictOrError(res, "恢复自动检测能力失败");
      return;
    }
    await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
  });

  const removeModelEntry = async (provider, model) => {
    const ok = await showConfirm(
      `确认从「${provider.name}」的模型列表里移除 ${model.id} 吗？`,
      { title: "移除模型", tone: "warning", confirmText: "移除", cancelText: "取消" },
    );
    if (!ok) return;
    await run(`del-model-${model.id}`, async () => {
      const res = await deleteAiProviderModel(provider.id, model.id, revision);
      if (!res.ok || !res.data?.success) {
        await handleConflictOrError(res, "移除模型失败");
        return;
      }
      setMessage(`已移除模型 ${model.id}`);
      await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
    });
  };

  const updateSlotDraft = (slotId, patch) => {
    dirtySlotIdsRef.current.add(slotId);
    syncDirtyState();
    setSlotDrafts((prev) => ({ ...prev, [slotId]: { ...(prev[slotId] || {}), ...patch } }));
  };

  const jumpToBindSlot = (slotId, providerId, protocol) => {
    const curSlotDraft = slotDrafts[slotId] || slotDraftFromBinding(snapshot?.slots?.[slotId]);
    const patch = {
      mode: "registry_ref",
      provider_id: providerId,
      fallback_cloud_egress_confirmed: false,
    };
    if (slotId === "draw_image") {
      const allowed = allowedImageDialectsForProtocol(protocol);
      if (!allowed.some((o) => o.id === (curSlotDraft.image_dialect || "auto"))) {
        patch.image_dialect = "auto";
      }
    }
    if (slotId === "laser_feedback" || slotId === "voice_jev") {
      const curModel = String(curSlotDraft.model_id || "").trim();
      if (protocol === "typesafe" && (!curModel || curModel.startsWith("typesafe/"))) {
        patch.model_id = DEFAULT_TYPESAFE_JEV_MODEL;
      } else if (protocol === "openrouter" && (!curModel || /^jev-/i.test(curModel))) {
        patch.model_id = DEFAULT_JEV_MODEL;
      }
    }
    const prevProv = curSlotDraft.provider_id ? selectProviderById(providers, curSlotDraft.provider_id) : null;
    const nextVoiceModel = nextModelForVoiceProtocolSwitch(
      slotId,
      prevProv?.protocol || "",
      protocol,
      curSlotDraft.model_id,
    );
    if (nextVoiceModel !== null) {
      patch.model_id = nextVoiceModel;
    }
    updateSlotDraft(slotId, patch);
    setPostSaveGuide(null);
    setActiveView("slots");
    setExpandedSlotId(slotId);
    window.setTimeout(() => {
      document.getElementById(`ai-slot-card-${slotId}`)?.scrollIntoView?.({ block: "nearest" });
    }, 60);
  };

  const resetSlotDraft = (def) => {
    dirtySlotIdsRef.current.delete(def.id);
    syncDirtyState();
    setSlotDrafts((prev) => ({
      ...prev,
      [def.id]: slotDraftFromBinding(snapshot?.slots?.[def.id]),
    }));
  };

  const saveSlot = (def) => run(`slot-${def.id}`, async () => {
    const sd = slotDrafts[def.id] || { mode: "legacy_standalone" };
    let binding;
    if (sd.mode === "registry_ref") {
      const target = selectProviderById(providers, sd.provider_id);
      if (!target) {
        setErrorMsg("请先选择一个有效账号");
        return;
      }
      const modelId = String(sd.model_id || "").trim();
      if (!modelId) {
        setErrorMsg("请先填写或选择模型 ID");
        return;
      }
      if (def.id === "laser_feedback" || def.id === "voice_jev") {
        if (target.protocol === "typesafe") {
          const modelErr = jevModelError(modelId, TYPESAFE_SYSTEMONE_URL);
          if (modelErr) {
            setErrorMsg(modelErr);
            return;
          }
        } else if (def.id === "laser_feedback" && target.protocol === "openrouter") {
          const modelErr = jevModelError(modelId, DEFAULT_JEV_DECISIONS_URL);
          if (modelErr) {
            setErrorMsg(modelErr);
            return;
          }
        }
      }
      const extras = {};
      if (def.supportsEditModel && String(sd.edit_model_id || "").trim()) {
        extras.edit_model_id = String(sd.edit_model_id).trim();
      }
      if (def.id === "draw_image") {
        const allowed = allowedImageDialectsForProtocol(target.protocol);
        const rawDialect = String(sd.image_dialect || "auto");
        const validDialect = allowed.some((o) => o.id === rawDialect) ? rawDialect : "auto";
        if (validDialect !== "auto") {
          extras.image_dialect = validDialect;
        }
      }
      if (def.supportsVoiceExtras) {
        const voiceVal = String(sd.voice || "").trim();
        if (voiceVal) extras.voice = voiceVal;
        const speedStr = String(sd.speed || "").trim();
        if (speedStr) {
          const parsedSpeed = Number(speedStr);
          if (!Number.isFinite(parsedSpeed) || parsedSpeed < 0.5 || parsedSpeed > 2.0) {
            setErrorMsg("语速须在 0.5 ～ 2.0 之间");
            return;
          }
          extras.speed = parsedSpeed;
        }
        if (def.id === "voice_tts" && target.protocol === "gpt_sovits") {
          const rawPromptText = String(sd.prompt_text || "");
          const promptTextVal = rawPromptText.trim();
          if (/[\u0000-\u001f\u007f-\u009f]/.test(rawPromptText)) {
            setErrorMsg("参考原话不能包含控制字符");
            return;
          }
          if ([...promptTextVal].length > 500) {
            setErrorMsg("参考原话不能超过 500 个字符");
            return;
          }
          if (promptTextVal) {
            extras.prompt_text = promptTextVal;
          }
        }
      }
      const supportsFallback = slotAllowsFallback(def.id, effectiveCatalog);
      let fallback = null;
      if (supportsFallback && String(sd.fallback_provider_id || "").trim()) {
        const fbProv = selectProviderById(providers, sd.fallback_provider_id);
        if (!fbProv) {
          setErrorMsg("请先选择一个有效的备用账号");
          return;
        }
        const fbModel = String(sd.fallback_model_id || "").trim();
        if (!fbModel) {
          setErrorMsg("已选择备用账号，请同时填写备用模型 ID");
          return;
        }
        const needsEgress = isFallbackCloudEgress(target, fbProv);
        if (needsEgress && !sd.fallback_cloud_egress_confirmed) {
          setErrorMsg("本机主模型切往云端备用模型前，请先勾选下方出网确认");
          return;
        }
        fallback = {
          provider_id: fbProv.id,
          model_id: fbModel,
          expected_binding_scope: fbProv.binding_scope,
          cloud_egress_confirmed: needsEgress ? Boolean(sd.fallback_cloud_egress_confirmed) : false,
        };
      }
      binding = {
        mode: "registry_ref",
        provider_id: target.id,
        model_id: modelId,
        expected_binding_scope: target.binding_scope,
        extras,
        ...(fallback ? { fallback } : {}),
      };
    } else {
      binding = { mode: "legacy_standalone" };
    }
    const res = await setAiSlotBinding(def.id, binding, revision);
    if (!res.ok || !res.data?.success) {
      await handleConflictOrError(res, `保存「${def.label}」失败`);
      return;
    }
    dirtySlotIdsRef.current.delete(def.id);
    syncDirtyState();
    setMessage(`已保存「${def.label}」`);
    await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
    onRegistryChanged?.();
  });

  const startLegacyImportPreview = () => run("import-preview", async () => {
    setImportSnapshotDrifted(false);
    const res = await previewLegacyImport();
    if (!res.ok || !res.data?.success) {
      setErrorMsg(`扫描旧配置失败：${aiProviderErrorMessage(res)}`);
      return;
    }
    const preview = res.data.result;
    setImportPreview(preview);
    setImportIdempotencyKey(generateIdempotencyKey());
    const defaults = (Array.isArray(preview?.candidates) ? preview.candidates : [])
      .filter((c) => !c.already_imported)
      .map((c) => c.candidate_id);
    setSelectedCandidateIds(defaults);
  });

  const runLegacyImportCommit = () => run("import-commit", async () => {
    if (!importPreview) return;
    if (selectedCandidateIds.length === 0) {
      setErrorMsg("请至少勾选 1 项待导入账号");
      return;
    }
    const res = await commitLegacyImport({
      previewToken: importPreview.preview_token,
      idempotencyKey: importIdempotencyKey || generateIdempotencyKey(),
      selectedCandidateIds,
      expectedRegistryRevision: revision,
    });
    if (!res.ok || !res.data?.success) {
      if (isImportSnapshotChanged(res)) {
        setImportSnapshotDrifted(true);
        setErrorMsg("旧配置在预览后发生了变更，请点击「重新预览」核对后再导入。");
        return;
      }
      await handleConflictOrError(res, "提交旧配置导入失败");
      return;
    }
    const result = res.data.result || {};
    const createdCount = Number(result.created_count ?? 0);
    const replayText = result.idempotent_replay ? "（幂等重放，未重复创建）" : "";
    setImportPreview(null);
    setImportSnapshotDrifted(false);
    setMessage(
      `导入完成：新增 ${createdCount} 项账号${replayText}。各功能仍保持原样，可切到「功能模型分配」按需启用。`,
    );
    await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
    onRegistryChanged?.();
  });

  const runCleanupLegacy = async () => {
    const ok = await showConfirm(
      "只清理「已不再被任何旧配置功能使用」的画板 / Jev 旧密钥，不影响这里已保存的密钥。确定继续吗？",
      { title: "清理旧密钥", tone: "warning", confirmText: "确认清理", cancelText: "取消" },
    );
    if (!ok) return;
    await run("cleanup-legacy", async () => {
      const res = await cleanupLegacySecrets({
        secretNames: ["draw_ai_api_key", "jev_api_key"],
        expectedRegistryRevision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleConflictOrError(res, "清理旧密钥失败");
        return;
      }
      const data = res.data.result || {};
      const deleted = Array.isArray(data.deleted_secret_names) ? data.deleted_secret_names : [];
      const skipped = Array.isArray(data.skipped_referenced_names) ? data.skipped_referenced_names : [];
      setMessage(
        deleted.length
          ? `已清理旧密钥：${deleted.join("、")}${skipped.length ? `（跳过仍在引用：${skipped.join("、")}）` : ""}`
          : `没有可清理的旧密钥${skipped.length ? `（仍在引用：${skipped.join("、")}）` : ""}`,
      );
      await loadSnapshot({ silent: true, syncDrafts: "preserveDirty" });
      onRegistryChanged?.();
    });
  };

  const catalogProvider = catalogProviderId ? selectProviderById(providers, catalogProviderId) : null;

  return (
    <div className="ai-registry-panel" id="ai-provider-registry-panel">
      <div className="ai-registry-subtabs" role="tablist" aria-label="账号与模型分区">
        <button
          type="button"
          role="tab"
          id="ai-reg-view-accounts"
          aria-controls="ai-reg-accounts-pane"
          aria-selected={activeView === "accounts"}
          className={`ai-registry-subtab${activeView === "accounts" ? " is-active" : ""}`}
          onClick={() => setActiveView("accounts")}
        >
          <span>我的账号</span>
          <span className="ai-registry-count">{providers.length}</span>
        </button>
        <button
          type="button"
          role="tab"
          id="ai-reg-view-slots"
          aria-controls="ai-reg-slots"
          aria-selected={activeView === "slots"}
          className={`ai-registry-subtab${activeView === "slots" ? " is-active" : ""}`}
          onClick={() => setActiveView("slots")}
        >
          <span>功能模型分配</span>
          {dirtySlotList.length > 0 ? (
            <span className="ai-registry-dirty-dot" role="img" title={`有 ${dirtySlotList.length} 项未保存`} aria-label="有未保存修改" />
          ) : null}
        </button>
      </div>

      {errorMsg ? <p className="wb-stale-notice" id="ai-reg-error" role="alert">{errorMsg}</p> : null}
      {message ? <p className="draw-ai-message" id="ai-reg-message" role="status">{message}</p> : null}
      {postSaveGuide && Array.isArray(postSaveGuide.slots) && postSaveGuide.slots.length > 0 ? (
        <div className="ai-registry-card" id="ai-reg-post-save-slots" role="region" aria-label="可绑定功能">
          <div className="ai-registry-card-head">
            <span className="draw-ai-muted">可将「{postSaveGuide.providerName}」绑定到以下功能：</span>
            <button type="button" className="btn btn-ghost" onClick={() => setPostSaveGuide(null)}>关闭</button>
          </div>
          <div className="ai-registry-cap-row">
            {postSaveGuide.slots.map((slot) => (
              <button
                key={slot.id}
                type="button"
                id={`ai-reg-bind-slot-${slot.id}`}
                data-bind-slot={slot.id}
                className="btn btn-ghost"
                onClick={() => jumpToBindSlot(slot.id, postSaveGuide.providerId, postSaveGuide.protocol)}
              >
                {slot.label}
              </button>
            ))}
          </div>
        </div>
      ) : null}
      {snapshot?.voice_sync?.applied_mode === "pending" ? (
        <p className={voiceSyncTimedOut ? "wb-stale-notice" : "draw-ai-message"} id="ai-reg-voice-sync-pending" role="status">
          {voiceSyncTimedOut ? (
            <>
              语音同步等待超时，请手动刷新检查最新状态。{" "}
              <button
                type="button"
                id="ai-reg-voice-sync-retry"
                className="btn btn-ghost"
                onClick={() => {
                  setVoiceSyncTimedOut(false);
                  setVoiceSyncPollEpoch((n) => n + 1);
                  void loadSnapshot({ silent: false, syncDrafts: "preserveDirty" });
                }}
              >
                立即刷新
              </button>
            </>
          ) : (
            "语音服务正在启停或重载中，变更已排队待同步…"
          )}
        </p>
      ) : null}
      {snapshot?.voice_sync && snapshot.voice_sync.applied_mode !== "pending" && (snapshot.voice_sync.last_sync_error || (Array.isArray(snapshot.voice_sync.revoked_slots) && snapshot.voice_sync.revoked_slots.length > 0)) ? (
        <p className="wb-stale-notice" id="ai-reg-voice-sync-notice" role="status">
          {snapshot.voice_sync.applied_mode === "echo_mode"
            ? "语音服务当前处于回声模式，尚未进入对话同步"
            : `语音运行态已即时同步（已阻断失效项：${(snapshot.voice_sync.revoked_slots || []).join("、") || "无"}）`}
          {snapshot.voice_sync.last_sync_error ? ` · ${snapshot.voice_sync.last_sync_error}` : ""}
        </p>
      ) : null}
      {loading ? <p className="draw-ai-muted">正在加载账号与模型…</p> : null}

      {/* 分区 1：我的账号 */}
      <div
        id="ai-reg-accounts-pane"
        role="tabpanel"
        aria-labelledby="ai-reg-view-accounts"
        className="ai-registry-section"
        hidden={activeView !== "accounts"}
      >
        <div className="ai-registry-toolbar">
          <span className="draw-ai-muted">填一次 API Key，就能给画板、激光调参和小智语音一起用。</span>
          <div className="draw-ai-actions">
            <button type="button" id="ai-reg-add-btn" className="primary-button" disabled={Boolean(busy)} onClick={openCreateForm}>
              新增账号
            </button>
            <button
              type="button"
              id="ai-reg-maintenance-toggle"
              className="btn btn-ghost"
              aria-expanded={maintenanceOpen}
              onClick={() => setMaintenanceOpen((prev) => !prev)}
            >
              {maintenanceOpen ? "收起维护" : "维护 ▾"}
            </button>
          </div>
        </div>

        {maintenanceOpen ? (
          <div className="ai-registry-maintenance-bar" id="ai-reg-maintenance-bar">
            <div className="draw-ai-actions">
              <button type="button" id="ai-reg-import-btn" className="btn btn-ghost" disabled={Boolean(busy)} onClick={startLegacyImportPreview}>
                {busy === "import-preview" ? "扫描中…" : "从旧配置导入"}
              </button>
              <button type="button" id="ai-reg-cleanup-btn" className="btn btn-ghost" disabled={Boolean(busy)} onClick={runCleanupLegacy}>
                清理旧密钥
              </button>
            </div>
            <span className="draw-ai-muted">配置版本 #{revision}</span>
          </div>
        ) : null}

        {/* 两步旧配置导入向导 */}
        {importPreview ? (
          <section className="ai-registry-card" id="ai-reg-import-wizard" aria-label="旧配置导入预览">
            <div className="ai-registry-card-head">
              <strong>从旧配置导入（不会自动改动正在用的功能）</strong>
              <button type="button" className="btn btn-ghost" onClick={() => setImportPreview(null)}>关闭</button>
            </div>
            <p className="draw-ai-muted" id="ai-reg-import-security-note" role="note">
              安全说明：导入只会把旧密钥复制进统一账号，不会自动删除旧独立密钥；手工清理前，旧 Jev 密钥副本仍可能被读取；若后续降级回旧版本软件，旧版本仍会使用旧独立配置与旧密钥。
            </p>
            {Number(importPreview.exceeds_limit_count) > 0 ? (
              <p className="wb-stale-notice" id="ai-reg-import-limit-warn" role="note">
                超出账本 {importPreview.max_providers ?? 32} 条上限：有 {importPreview.exceeds_limit_count} 个候选项无法直接导入，请先精简或取消部分勾选。
              </p>
            ) : null}
            {Array.isArray(importPreview.conflicts) && importPreview.conflicts.length > 0 ? (
              <p className="draw-ai-muted">冲突提示：{importPreview.conflicts.join("；")}</p>
            ) : null}
            {Array.isArray(importPreview.candidates) && importPreview.candidates.length > 0 ? (
              <div className="ai-registry-import-list">
                {importPreview.candidates.map((c) => {
                  const checked = selectedCandidateIds.includes(c.candidate_id);
                  return (
                    <label key={c.candidate_id} className="checkbox-row ai-registry-import-row">
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={Boolean(c.already_imported)}
                        onChange={(e) => {
                          setSelectedCandidateIds((prev) => (
                            e.target.checked
                              ? [...new Set([...prev, c.candidate_id])]
                              : prev.filter((id) => id !== c.candidate_id)
                          ));
                        }}
                      />
                      <span>
                        <strong>{c.suggested_name}</strong>（{c.protocol} · {c.base_url}）
                        {c.already_imported ? " · 已导入" : c.has_key ? " · 含密钥副本" : " · 无密钥"}
                      </span>
                    </label>
                  );
                })}
              </div>
            ) : (
              <p className="draw-ai-muted">当前旧配置中没有可导入的新账号。</p>
            )}
            <div className="draw-ai-actions">
              {importSnapshotDrifted ? (
                <button type="button" id="ai-reg-import-repreview" className="primary-button" disabled={Boolean(busy)} onClick={startLegacyImportPreview}>
                  重新预览
                </button>
              ) : (
                <button
                  type="button"
                  id="ai-reg-import-commit"
                  className="primary-button"
                  disabled={Boolean(busy) || selectedCandidateIds.length === 0}
                  onClick={runLegacyImportCommit}
                >
                  {busy === "import-commit" ? "导入中…" : `确认导入（${selectedCandidateIds.length} 项）`}
                </button>
              )}
            </div>
          </section>
        ) : null}

        {/* 单项新建 / 编辑账号表单 */}
        {editingId ? (
          <section className="ai-registry-card" id="ai-reg-provider-form" aria-label="账号表单">
            <div className="ai-registry-card-head">
              <strong>{editingId === "new" ? "新增账号" : `编辑账号：${editingExisting?.name || editingId}`}</strong>
              <button type="button" id="ai-reg-cancel-btn" className="btn btn-ghost" onClick={closeProviderForm}>取消</button>
            </div>
            {editingStaleNotice ? (
              <div className="wb-stale-notice" id="ai-reg-edit-stale-notice" role="alert">
                <span>该账号已在其他操作中被更新，当前草稿基于旧版本 #{editingBaseRevision}。</span>
                <button type="button" id="ai-reg-edit-reload-btn" className="btn btn-ghost" onClick={reloadEditingDraft}>
                  重新载入最新内容
                </button>
              </div>
            ) : null}

            {editingId === "new" ? (
              <div className="ai-registry-subtabs" id="ai-reg-entry-modes" role="tablist" aria-label="添加方式">
                <button
                  type="button"
                  role="tab"
                  id="ai-reg-entry-vendor"
                  aria-selected={entryMode === "vendor"}
                  className={`ai-registry-subtab${entryMode === "vendor" ? " is-active" : ""}`}
                  onClick={() => { setEntryMode("vendor"); setErrorMsg(""); }}
                >
                  选厂商
                </button>
                <button
                  type="button"
                  role="tab"
                  id="ai-reg-entry-key"
                  aria-selected={entryMode === "key"}
                  className={`ai-registry-subtab${entryMode === "key" ? " is-active" : ""}`}
                  onClick={() => { setEntryMode("key"); setErrorMsg(""); }}
                >
                  只粘 Key
                </button>
                <button
                  type="button"
                  role="tab"
                  id="ai-reg-entry-url"
                  aria-selected={entryMode === "url"}
                  className={`ai-registry-subtab${entryMode === "url" ? " is-active" : ""}`}
                  onClick={() => { setEntryMode("url"); setErrorMsg(""); }}
                >
                  只粘地址
                </button>
              </div>
            ) : null}

            {editingId === "new" && entryMode === "key" ? (() => {
              const trimmedKey = keyOnlyInput.trim();
              const hasInnerSpace = Boolean(trimmedKey && /\s/.test(trimmedKey));
              const suggested = suggestVendorsByKeyPrefix(effectiveCatalog, keyOnlyInput)
                .filter((v) => v.legacy_protocol);
              const suggestedIds = new Set(suggested.map((v) => v.id));
              return (
                <div className="ai-registry-section" id="ai-reg-entry-key-pane">
                  <label className="draw-ai-field">
                    <span>API Key</span>
                    <input
                      type="password"
                      id="ai-reg-key-only-input"
                      autoComplete="new-password"
                      value={keyOnlyInput}
                      placeholder="粘贴 API Key（如 sk-or-... / AIza... / sk-proj-... / sk-...）"
                      onChange={(e) => {
                        setKeyOnlyInput(e.target.value);
                        if (!e.target.value.trim()) {
                          setKeyCustomUrlOpen(false);
                          setKeyInlineUrl("");
                        }
                      }}
                    />
                  </label>
                  <p className="draw-ai-muted" id="ai-reg-key-offline-note">
                    本地按前缀识别厂商，确认厂商前不会联网或发出密钥。
                  </p>
                  {hasInnerSpace ? (
                    <p className="wb-stale-notice" id="ai-reg-key-space-warn" role="alert">
                      密钥中含有空格或换行，请检查后再选择厂商。
                    </p>
                  ) : null}
                  {!hasInnerSpace && suggested.length > 0 ? (
                    <div className="ai-registry-cap-row" id="ai-reg-key-suggestions">
                      {suggested.map((v) => {
                        const shortLabel = QUICK_VENDOR_PICKS.find((item) => item.id === v.id)?.label || v.name;
                        return (
                          <button
                            key={v.id}
                            type="button"
                            id={`ai-reg-key-confirm-${v.id}`}
                            data-key-suggest-vendor={v.id}
                            className="ai-cap-toggle is-active"
                            onClick={() => confirmVendorFromKey(v.id)}
                          >
                            {suggested.length === 1 ? `确认：${shortLabel}` : shortLabel}
                          </button>
                        );
                      })}
                      {!suggestedIds.has("custom_openai_compat") ? (
                        <button
                          type="button"
                          id="ai-reg-key-confirm-custom_openai_compat"
                          data-key-suggest-vendor="custom_openai_compat"
                          className={`ai-cap-toggle${keyCustomUrlOpen ? " is-active" : ""}`}
                          onClick={() => confirmVendorFromKey("custom_openai_compat")}
                        >
                          其他 OpenAI 兼容地址
                        </button>
                      ) : null}
                    </div>
                  ) : null}
                  {!hasInnerSpace && trimmedKey.length >= 4 && suggested.length === 0 ? (
                    <div className="ai-registry-cap-row" id="ai-reg-key-manual-vendors">
                      <span className="draw-ai-muted">未匹配固定前缀，请点选目标厂商：</span>
                      {vendorPicks.filter((item) => !["magpie", "ollama", "custom_loopback", "edge_tts"].includes(item.id)).map((item) => (
                        <button
                          key={item.id}
                          type="button"
                          id={`ai-reg-key-confirm-${item.id}`}
                          data-key-suggest-vendor={item.id}
                          className={`ai-cap-toggle${keyCustomUrlOpen && item.id === "custom_openai_compat" ? " is-active" : ""}`}
                          onClick={() => confirmVendorFromKey(item.id)}
                        >
                          {item.label}
                        </button>
                      ))}
                    </div>
                  ) : null}
                  {!hasInnerSpace && trimmedKey.length >= 4 && keyCustomUrlOpen ? (() => {
                    const inlineCheck = analyzePastedProviderUrl(effectiveCatalog, keyInlineUrl);
                    return (
                      <div className="ai-registry-section" id="ai-reg-key-inline-url-box">
                        <label className="draw-ai-field">
                          <span>自定义接口地址</span>
                          <input
                            type="text"
                            id="ai-reg-key-inline-url"
                            value={keyInlineUrl}
                            placeholder="例如 https://relay.example.com/v1"
                            onChange={(e) => setKeyInlineUrl(e.target.value)}
                          />
                        </label>
                        {!inlineCheck.empty && !inlineCheck.ok ? (
                          <p className="wb-stale-notice" id="ai-reg-key-inline-url-error" role="alert">{inlineCheck.error}</p>
                        ) : null}
                        {inlineCheck.ok ? (
                          <p className="draw-ai-muted" id="ai-reg-key-inline-url-status" role="status">{inlineCheck.summary}</p>
                        ) : null}
                        <div className="draw-ai-actions">
                          <button
                            type="button"
                            id="ai-reg-key-inline-confirm"
                            className="primary-button"
                            disabled={!inlineCheck.ok}
                            onClick={confirmCustomUrlAndKey}
                          >
                            带入地址与密钥
                          </button>
                        </div>
                      </div>
                    );
                  })() : null}
                </div>
              );
            })() : null}

            {editingId === "new" && entryMode === "url" ? (() => {
              const analysis = analyzePastedProviderUrl(effectiveCatalog, urlOnlyInput);
              return (
                <div className="ai-registry-section" id="ai-reg-entry-url-pane">
                  <label className="draw-ai-field">
                    <span>接口地址</span>
                    <input
                      type="text"
                      id="ai-reg-url-only-input"
                      value={urlOnlyInput}
                      placeholder="粘贴服务地址（如 https://api.siliconflow.cn/v1 或 http://127.0.0.1:3425/v1）"
                      onChange={(e) => setUrlOnlyInput(e.target.value)}
                    />
                  </label>
                  {analysis.empty ? (
                    <p className="draw-ai-muted" id="ai-reg-url-offline-note">
                      本地自动比对目录识别厂商与区域；未命中地址仅发免费 /models 校验。
                    </p>
                  ) : null}
                  {!analysis.empty && !analysis.ok ? (
                    <p className="wb-stale-notice" id="ai-reg-url-error" role="alert">{analysis.error}</p>
                  ) : null}
                  {analysis.ok ? (
                    <p className="draw-ai-muted" id="ai-reg-url-match-status" role="status">{analysis.summary}</p>
                  ) : null}
                  <div className="draw-ai-actions">
                    <button
                      type="button"
                      id="ai-reg-url-apply-btn"
                      className="primary-button"
                      disabled={!analysis.ok}
                      onClick={() => applyAnalyzedUrlToDraft(analysis)}
                    >
                      填入账号表单
                    </button>
                  </div>
                </div>
              );
            })() : null}

            {editingId !== "new" || entryMode === "vendor" ? (
              <>
                {editingId === "new" ? (
                  <div className="ai-registry-cap-row" id="ai-reg-vendor-chips" role="group" aria-label="常用厂商">
                    {vendorPicks.map((item) => {
                      const active = draft.vendor_id === item.id;
                      return (
                        <button
                          key={item.id}
                          type="button"
                          id={`ai-reg-vendor-${item.id}`}
                          data-vendor-pick={item.id}
                          aria-pressed={active}
                          className={`ai-cap-toggle${active ? " is-active" : ""}`}
                          onClick={() => applyVendorSelection(item.id)}
                        >
                          {item.label}
                        </button>
                      );
                    })}
                  </div>
                ) : null}
                <div className="ai-registry-form-grid">
                  <label className="draw-ai-field">
                    <span>账号名称</span>
                    <input
                      type="text"
                      id="ai-reg-name"
                      value={draft.name}
                      placeholder={draft.protocol === "typesafe" ? "例如 TypeSafe 官方" : "例如 阿里云百炼 / 本机 Ollama"}
                      onChange={(e) => setDraft((p) => ({ ...p, name: e.target.value, name_auto: false }))}
                    />
                  </label>
                  <label className="draw-ai-field">
                    <span>服务类型</span>
                    <select
                      className="select-input"
                      id="ai-reg-protocol"
                      value={draft.protocol}
                      onChange={(e) => updateDraftProtocol(e.target.value)}
                    >
                      {AI_PROVIDER_PROTOCOLS.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
                    </select>
                  </label>
                  {editingId === "new" && Array.isArray(selectedVendorSpec?.regions) && selectedVendorSpec.regions.length > 1 ? (
                    <label className="draw-ai-field is-wide">
                      <span>接入区域</span>
                      <select
                        className="select-input"
                        id="ai-reg-region"
                        value={draft.region_id || selectedVendorSpec.regions[0]?.id || ""}
                        onChange={(e) => updateDraftRegion(e.target.value)}
                      >
                        {selectedVendorSpec.regions.map((r) => (
                          <option key={r.id} value={r.id}>{r.label}</option>
                        ))}
                      </select>
                    </label>
                  ) : null}
                  {draft.protocol === "local_gateway" ? (
                    <label className="draw-ai-field">
                      <span>本机网关预设</span>
                      <select
                        className="select-input"
                        id="ai-reg-gateway-preset"
                        value={draft.gateway_preset || "custom_loopback"}
                        onChange={(e) => updateGatewayPreset(e.target.value)}
                      >
                        {LOCAL_GATEWAY_PRESETS.map((g) => <option key={g.id} value={g.id}>{g.label}</option>)}
                      </select>
                    </label>
                  ) : null}
                  <label className={`draw-ai-field${draft.protocol === "local_gateway" ? "" : " is-wide"}`}>
                    <span>接口地址</span>
                    <input
                      type="text"
                      id="ai-reg-base-url"
                      value={draft.base_url}
                      placeholder={selectedVendorSpec ? (pickVendorDefaultBaseUrl(selectedVendorSpec, draft.region_id) || protoInfo.defaultBaseUrl) : protoInfo.defaultBaseUrl}
                      onChange={(e) => updateDraftBaseUrl(e.target.value)}
                    />
                  </label>
                  {protocolIsKeyless(draft.protocol) ? (
                    <p className="draw-ai-muted is-wide" id="ai-reg-keyless-note">
                      微软 Edge 在线朗读免密钥，无需填写 API Key。
                    </p>
                  ) : (
                    <>
                      {editingExisting ? (
                        <label className="draw-ai-field">
                          <span>密钥处理方式</span>
                          <select
                            className="select-input"
                            id="ai-reg-key-action"
                            value={draft.key_action}
                            onChange={(e) => updateDraftKeyAction(e.target.value)}
                          >
                            <option value="keep" disabled={Boolean(editingExisting.has_key && scopeChanged)}>保留原密钥（改地址或服务类型时不可用）</option>
                            <option value="set">填写新密钥</option>
                            {editingExisting.has_key || protoInfo.allowsOptionalKey ? (
                              <option value="clear">{protoInfo.allowsOptionalKey ? "清空密钥（同时允许免密）" : "清空已存密钥"}</option>
                            ) : null}
                          </select>
                        </label>
                      ) : null}
                      {editingId === "new" || draft.key_action === "set" ? (
                        <label className={`draw-ai-field${editingExisting ? "" : " is-wide"}`}>
                          <span>API Key</span>
                          <input
                            type="password"
                            id="ai-reg-api-key"
                            autoComplete="new-password"
                            value={draft.api_key}
                            placeholder={keyPlaceholder}
                            onChange={(e) => setDraft((p) => ({ ...p, api_key: e.target.value }))}
                          />
                        </label>
                      ) : null}
                    </>
                  )}
                </div>
                {dashscopeSuggestion ? (
                  <div className="wb-stale-notice" id="ai-reg-dashscope-compat-hint" role="note">
                    <span>{dashscopeSuggestion.message}</span>{" "}
                    <button
                      type="button"
                      id="ai-reg-switch-dashscope-btn"
                      className="btn btn-ghost"
                      disabled={Boolean(busy)}
                      onClick={() => {
                        const hit = matchVendorByUrl(effectiveCatalog, dashscopeSuggestion.suggestedBaseUrl);
                        setDraft((prev) => ({
                          ...prev,
                          vendor_id: editingId === "new" ? "dashscope" : "",
                          region_id: editingId === "new" ? (hit?.region?.id || "cn_beijing") : "",
                          protocol: dashscopeSuggestion.suggestedProtocol,
                          gateway_preset: "",
                          base_url: dashscopeSuggestion.suggestedBaseUrl,
                          key_requirement: "required",
                          key_action: editingExisting?.has_key ? "set" : prev.key_action,
                          api_key: editingExisting?.has_key ? "" : prev.api_key,
                        }));
                      }}
                    >
                      {dashscopeSuggestion.actionLabel}
                    </button>
                  </div>
                ) : null}
                {protoInfo.allowsOptionalKey && !protocolIsKeyless(draft.protocol) ? (
                  <label className="checkbox-row draw-label">
                    <input
                      type="checkbox"
                      id="ai-reg-optional-key"
                      checked={draft.key_requirement === "optional"}
                      onChange={(e) => setDraft((p) => ({ ...p, key_requirement: e.target.checked ? "optional" : "required" }))}
                    />
                    {draft.protocol === "gpt_sovits"
                      ? "未填密钥时允许免密调用（已存密钥仍会随请求发送）"
                      : "未填密钥时允许本机匿名调用（已存密钥仍会随请求发送）"}
                  </label>
                ) : null}
                {draft.protocol === "typesafe" ? (
                  <p className="draw-ai-muted" id="ai-reg-typesafe-note">
                    仅用于激光反馈分析与语音前置筛选（默认模型 jev-latest）；密钥只发往 api.typesafe.ai。
                  </p>
                ) : null}
                {!protocolIsKeyless(draft.protocol) && requiresKeyResetOnScopeChange ? (
                  <p className="wb-stale-notice" role="note">已修改服务类型或接口地址，旧密钥不能跨目标沿用，请改选“填写新密钥”或“清空密钥”。</p>
                ) : null}
                <label className="checkbox-row draw-label">
                  <input
                    type="checkbox"
                    id="ai-reg-enabled"
                    checked={Boolean(draft.enabled)}
                    onChange={(e) => setDraft((p) => ({ ...p, enabled: e.target.checked }))}
                  />
                  启用该账号
                </label>
                {editingExisting?.binding_scope ? (
                  <p className="draw-ai-muted">当前绑定目标：{formatScopeDisplay(editingExisting.binding_scope)}</p>
                ) : null}
                <div className="draw-ai-actions">
                  <button
                    type="button"
                    id="ai-reg-save-btn"
                    className="primary-button"
                    disabled={Boolean(busy) || (!protocolIsKeyless(draft.protocol) && requiresKeyResetOnScopeChange)}
                    onClick={saveProvider}
                  >
                    {busy === "save-provider" ? "保存中…" : "保存账号"}
                  </button>
                  <button
                    type="button"
                    id="ai-reg-test-draft-btn"
                    className="btn btn-ghost"
                    disabled={Boolean(busy) || !protocolSupportsHttpTest(draft.protocol)}
                    title={!protocolSupportsHttpTest(draft.protocol) ? "该协议不支持 HTTP 测试连接" : undefined}
                    onClick={testDraftConnection}
                  >
                    {busy === "test-draft" ? "测试中…" : "测试连接"}
                  </button>
                  <span className="draw-ai-muted" id="ai-reg-draft-test-note">
                    {draft.protocol === "typesafe"
                      ? "会发 1 次最小决策请求（可能产生极少量费用）"
                      : !protocolSupportsHttpTest(draft.protocol)
                        ? "不支持 HTTP 探测（保存后读取内置预设即可绑定）"
                        : "仅发 1 次免费只读请求"}
                  </span>
                </div>
              </>
            ) : null}
          </section>
        ) : null}

        {/* 账号清单（清爽两行 + 更多内联操作） */}
        {providers.length === 0 ? (
          <p className="draw-ai-muted">还没有添加账号。点击上方「新增账号」，或在「维护」里从旧配置一键导入。</p>
        ) : (
          <div className="ai-registry-list">
            {providers.map((provider) => {
              const isOpen = catalogProviderId === provider.id;
              const isMoreOpen = moreMenuProviderId === provider.id;
              const st = providerStatusView(provider);
              const proto = aiProtocolInfo(provider.protocol);
              const modelCount = Array.isArray(provider.models) ? provider.models.length : 0;
              return (
                <div key={provider.id} className="ai-registry-item" data-provider-id={provider.id}>
                  <div className="ai-registry-item-main">
                    <div className="ai-registry-item-info">
                      <div className="ai-registry-item-title">
                        <span className={`ai-registry-status-dot is-${st.tone}`} aria-hidden="true" />
                        <strong>{provider.name}</strong>
                        <span className="ai-registry-item-meta">
                          {proto?.shortLabel || proto?.label || provider.protocol}
                          {provider.gateway_preset ? ` · ${localGatewayPresetInfo(provider.gateway_preset)?.label || provider.gateway_preset}` : ""}
                        </span>
                      </div>
                      <span className="ai-registry-item-meta">
                        {st.label} · 已收录 {modelCount} 个模型
                      </span>
                    </div>
                    <div className="draw-ai-actions">
                      {provider.protocol === "typesafe" ? (
                        <span className="ai-registry-item-meta" data-provider-test-note={provider.id}>
                          测试会发 1 次最小决策请求（可能产生极少量费用）
                        </span>
                      ) : null}
                      <button
                        type="button"
                        className="btn btn-ghost"
                        disabled={Boolean(busy) || !protocolSupportsHttpTest(provider.protocol)}
                        title={
                          !protocolSupportsHttpTest(provider.protocol)
                            ? "该协议不支持 HTTP 测试连接"
                            : provider.protocol === "typesafe"
                              ? "会发 1 次最小决策请求（可能产生极少量费用）"
                              : undefined
                        }
                        onClick={() => testSavedProvider(provider)}
                      >
                        {protocolSupportsHttpTest(provider.protocol) ? "测试" : "不支持 HTTP 探测"}
                      </button>
                      <button type="button" className="btn btn-ghost" disabled={Boolean(busy)} onClick={() => openEditForm(provider)}>
                        编辑
                      </button>
                      <button
                        type="button"
                        className="btn btn-ghost"
                        data-provider-more={provider.id}
                        aria-expanded={isMoreOpen}
                        onClick={() => setMoreMenuProviderId(isMoreOpen ? "" : provider.id)}
                      >
                        {isMoreOpen ? "收起" : "更多 ▾"}
                      </button>
                    </div>
                  </div>
                  {isMoreOpen ? (
                    <div className="ai-registry-item-more">
                      <button type="button" className="btn btn-ghost" disabled={Boolean(busy)} onClick={() => refreshModels(provider)}>
                        {protocolUsesStaticModelPresets(provider.protocol)
                          ? `刷新模型 · 读取内置预设 (${modelCount})`
                          : `刷新模型 (${modelCount})`}
                      </button>
                      <button
                        type="button"
                        className="btn btn-ghost"
                        disabled={Boolean(busy)}
                        onClick={() => {
                          setCatalogProviderId(isOpen ? "" : provider.id);
                          setCatalogSearch("");
                          setCatalogPage(1);
                          setExpandedModelCapsId("");
                          if (provider.protocol === "edge_tts" || provider.protocol === "gpt_sovits" || provider.protocol === "doubao_ws") {
                            setManualModelCaps(["tts"]);
                          }
                        }}
                      >
                        {isOpen ? "收起模型" : "模型目录"}
                      </button>
                      <button type="button" className="btn btn-ghost" disabled={Boolean(busy)} onClick={() => toggleProviderEnabled(provider)}>
                        {provider.enabled ? "停用" : "启用"}
                      </button>
                      <button
                        type="button"
                        className="btn btn-ghost ai-registry-danger-btn"
                        disabled={Boolean(busy)}
                        onClick={() => removeProvider(provider)}
                      >
                        删除
                      </button>
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>
        )}

        {/* 选中账号的模型目录（默认展示精简标签，点「调整能力」才展开 8 个开关） */}
        {catalogProvider ? (
          <section className="ai-registry-card" id="ai-reg-catalog" aria-label="模型目录">
            <div className="ai-registry-card-head">
              <strong>{catalogProvider.name} · 模型目录</strong>
              <button type="button" className="btn btn-ghost" onClick={() => setCatalogProviderId("")}>关闭</button>
            </div>
            <div className="ai-registry-manual-model">
              <input
                type="text"
                id="ai-reg-manual-model-id"
                value={manualModelId}
                placeholder={catalogProvider.protocol === "typesafe" ? "手动添加模型 ID，例如 jev-latest" : "手动添加模型 ID，例如 qwen-image-2.0-pro"}
                onChange={(e) => setManualModelId(e.target.value)}
              />
              {catalogProvider.protocol === "typesafe" ? null : (
                <select
                  className="select-input"
                  aria-label="手工模型默认用途"
                  value={manualModelCaps[0] || "chat"}
                  onChange={(e) => setManualModelCaps(e.target.value === "image_gen" ? ["image_gen", "image_edit"] : [e.target.value])}
                >
                  <option value="chat">文本对话</option>
                  <option value="image_gen">生图 / 改图</option>
                  <option value="vision">视觉识图</option>
                  <option value="tts">语音合成</option>
                  <option value="asr">语音识别</option>
                </select>
              )}
              <button type="button" id="ai-reg-add-model-btn" className="btn btn-ghost" disabled={Boolean(busy)} onClick={() => addManualModel(catalogProvider)}>
                添加模型
              </button>
            </div>
            {Array.isArray(catalogProvider.models) && catalogProvider.models.length > 0 ? (() => {
              const q = catalogSearch.trim().toLowerCase();
              const filtered = q
                ? catalogProvider.models.filter((m) => (
                  String(m.id || "").toLowerCase().includes(q)
                  || String(m.display_name || "").toLowerCase().includes(q)
                ))
                : catalogProvider.models;
              const totalPages = Math.max(1, Math.ceil(filtered.length / CATALOG_PAGE_SIZE));
              const safePage = Math.min(catalogPage, totalPages);
              const startIdx = (safePage - 1) * CATALOG_PAGE_SIZE;
              const pageItems = filtered.slice(startIdx, startIdx + CATALOG_PAGE_SIZE);
              return (
                <>
                  <div className="ai-registry-manual-model">
                    <input
                      type="search"
                      id="ai-reg-model-search"
                      value={catalogSearch}
                      placeholder={`搜索模型（共 ${catalogProvider.models.length} 个）`}
                      onChange={(e) => {
                        setCatalogSearch(e.target.value);
                        setCatalogPage(1);
                      }}
                    />
                    <span className="draw-ai-muted" id="ai-reg-catalog-page-info">
                      第 {safePage}/{totalPages} 页 · {filtered.length} 条
                    </span>
                    <button
                      type="button"
                      id="ai-reg-catalog-prev"
                      className="btn btn-ghost"
                      disabled={safePage <= 1}
                      onClick={() => setCatalogPage((p) => Math.max(1, p - 1))}
                    >
                      上一页
                    </button>
                    <button
                      type="button"
                      id="ai-reg-catalog-next"
                      className="btn btn-ghost"
                      disabled={safePage >= totalPages}
                      onClick={() => setCatalogPage((p) => Math.min(totalPages, p + 1))}
                    >
                      下一页
                    </button>
                  </div>
                  {pageItems.length > 0 ? (
                    <div className="ai-registry-model-list">
                      {pageItems.map((model) => {
                        const effCaps = effectiveModelCapabilities(model);
                        const eff = new Set(effCaps);
                        const hasOverride = Array.isArray(model.capability_overrides);
                        const capsExpanded = expandedModelCapsId === model.id;
                        return (
                          <div key={model.id} className="ai-registry-model-row" data-model-id={model.id}>
                            <div className="ai-registry-model-head">
                              <div className="ai-registry-cap-row">
                                <code>{model.id}</code>
                                {effCaps.map((cap) => (
                                  <span key={cap} className="ai-cap-chip">{AI_CAPABILITY_LABELS[cap] || cap}</span>
                                ))}
                              </div>
                              <div className="draw-ai-actions">
                                <button
                                  type="button"
                                  className="btn btn-ghost"
                                  aria-expanded={capsExpanded}
                                  onClick={() => setExpandedModelCapsId(capsExpanded ? "" : model.id)}
                                >
                                  {capsExpanded ? "完成" : "调整能力"}
                                </button>
                                <button type="button" className="btn btn-ghost ai-registry-danger-btn" disabled={Boolean(busy)} onClick={() => removeModelEntry(catalogProvider, model)}>
                                  移除
                                </button>
                              </div>
                            </div>
                            {capsExpanded ? (
                              <div className="ai-registry-cap-row">
                                {AI_CAPABILITY_KEYS.map((cap) => {
                                  const active = eff.has(cap);
                                  return (
                                    <button
                                      key={cap}
                                      type="button"
                                      className={`ai-cap-toggle${active ? " is-active" : ""}`}
                                      disabled={Boolean(busy)}
                                      onClick={() => toggleModelCapabilityOverride(catalogProvider, model, cap)}
                                    >
                                      {AI_CAPABILITY_LABELS[cap]}
                                    </button>
                                  );
                                })}
                                {hasOverride ? (
                                  <button type="button" className="btn btn-ghost" disabled={Boolean(busy)} onClick={() => resetModelCapabilityOverride(catalogProvider, model)}>
                                    恢复自动识别
                                  </button>
                                ) : null}
                              </div>
                            ) : null}
                          </div>
                        );
                      })}
                    </div>
                  ) : (
                    <p className="draw-ai-muted">没有匹配的模型。</p>
                  )}
                </>
              );
            })() : (
              <p className="draw-ai-muted">
                {protocolUsesStaticModelPresets(catalogProvider.protocol)
                  ? "列表为空，点账号「更多 → 刷新模型 · 读取内置预设」，或在上方手动添加模型 ID。"
                  : "列表为空，点账号「更多 → 刷新模型」，或在上方手动添加模型 ID。"}
              </p>
            )}
          </section>
        ) : null}
      </div>

      {/* 分区 2：功能模型分配（原“用途槽位绑定”；按场景分 3 组、平时单行摘要、点击展开编辑） */}
      <section
        className="ai-registry-section"
        id="ai-reg-slots"
        role="tabpanel"
        aria-labelledby="ai-reg-view-slots"
        hidden={activeView !== "slots"}
      >
        <p className="draw-ai-muted">为每个功能挑选账号和模型；点任意一行即可展开修改，改好记得点该行「保存」。</p>
        {AI_SLOT_GROUPS.map((group) => {
          const groupDefs = AI_SLOT_DEFS.filter((d) => d.group === group.id);
          return (
            <div key={group.id} className="ai-registry-group" data-slot-group={group.id}>
              <h4 className="ai-registry-heading">{group.label}</h4>
              {group.id === "draw" && drawMasterDisabled && anyDrawSlotBound ? (
                <div className="wb-stale-notice" id="ai-reg-draw-master-off-notice" role="status">
                  <span>已绑定统一账号，待开启「模型设置」里的 AI 生图总开关后生效。</span>{" "}
                  {typeof onEnableDrawAi === "function" ? (
                    <button
                      type="button"
                      id="ai-reg-enable-draw-ai-btn"
                      className="btn btn-ghost"
                      disabled={Boolean(busy)}
                      onClick={() => run("enable-draw-ai", onEnableDrawAi)}
                    >
                      {busy === "enable-draw-ai" ? "开启中…" : "一键开启 AI 生图"}
                    </button>
                  ) : null}
                </div>
              ) : null}
              <div className="ai-registry-slot-list">
                {groupDefs.map((def) => {
                  const sd = slotDrafts[def.id] || slotDraftFromBinding(null);
                  const isDirty = dirtySlotSet.has(def.id);
                  const isExpanded = expandedSlotId === def.id;
                  const supportsFallback = slotAllowsFallback(def.id, effectiveCatalog);
                  const summary = slotSummaryView(snapshot?.slots?.[def.id], providers, def.id, drawMasterDisabled, effectiveCatalog);
                  const eligibleProviders = providers.filter((p) => isProviderAllowedForSlot(def.id, p, effectiveCatalog));
                  const selectedProv = sd.mode === "registry_ref" ? selectProviderById(providers, sd.provider_id) : null;
                  const unknownSelectedProvider = sd.mode === "registry_ref" && Boolean(sd.provider_id) && !selectedProv;
                  const incompatibleSelectedProvider = Boolean(selectedProv && !isProviderAllowedForSlot(def.id, selectedProv, effectiveCatalog));
                  const primaryCandidates = selectedProv ? rankSlotModelCandidates(def.id, selectedProv, { forEdit: false }) : [];
                  const editCandidates = def.supportsEditModel && selectedProv
                    ? rankSlotModelCandidates(def.id, selectedProv, { forEdit: true })
                    : [];
                  const fallbackProv = supportsFallback && sd.fallback_provider_id
                    ? selectProviderById(providers, sd.fallback_provider_id)
                    : null;
                  const fallbackCandidates = fallbackProv ? rankSlotModelCandidates(def.id, fallbackProv, { forEdit: false }) : [];
                  const needsCloudEgressConfirm = Boolean(
                    supportsFallback && sd.mode === "registry_ref" && isFallbackCloudEgress(selectedProv, fallbackProv),
                  );
                  const listId = `ai-slot-models-${def.id}`;
                  const editListId = `ai-slot-edit-models-${def.id}`;
                  const fbListId = `ai-slot-fallback-models-${def.id}`;
                  const showReasoningHint = def.id === "draw_text" && sd.mode === "registry_ref" && isReasoningModelSelected(selectedProv, sd.model_id);
                  return (
                    <div
                      key={def.id}
                      id={`ai-slot-card-${def.id}`}
                      className={`ai-registry-slot-card${isExpanded ? " is-expanded" : ""}`}
                      data-slot-id={def.id}
                    >
                      <button
                        type="button"
                        id={`ai-slot-toggle-${def.id}`}
                        className="ai-registry-slot-summary-btn"
                        aria-expanded={isExpanded}
                        onClick={() => setExpandedSlotId(isExpanded ? "" : def.id)}
                      >
                        <span className="ai-registry-slot-summary-left">
                          <strong>{def.label}</strong>
                          {isDirty ? <span className="ai-registry-dirty-chip">未保存</span> : null}
                          <span className={`ai-registry-slot-summary-value${summary.warn ? " is-warn" : ""}`}>
                            {summary.text}
                          </span>
                        </span>
                        <span className="ai-registry-slot-summary-action">{isExpanded ? "收起" : "更改"}</span>
                      </button>

                      <div className="ai-registry-slot-editor" id={`ai-slot-editor-${def.id}`} hidden={!isExpanded}>
                        <span className="draw-ai-muted">{def.hint}</span>
                        <div className="ai-registry-slot-controls">
                          <select
                            className="select-input"
                            id={`ai-slot-mode-${def.id}`}
                            aria-label={`${def.label}来源`}
                            value={sd.mode}
                            disabled={Boolean(busy)}
                            onChange={(e) => updateSlotDraft(def.id, { mode: e.target.value })}
                          >
                            <option value="legacy_standalone">沿用老设置</option>
                            <option value="registry_ref">用我的账号</option>
                          </select>
                          {sd.mode === "registry_ref" ? (
                            <>
                              <select
                                className="select-input"
                                id={`ai-slot-provider-${def.id}`}
                                aria-label={`${def.label}账号`}
                                value={sd.provider_id || ""}
                                disabled={Boolean(busy)}
                                onChange={(e) => {
                                  const nextProvId = e.target.value;
                                  const nextProv = selectProviderById(providers, nextProvId);
                                  const patch = { provider_id: nextProvId, fallback_cloud_egress_confirmed: false };
                                  if (def.id === "draw_image" && nextProv) {
                                    const allowed = allowedImageDialectsForProtocol(nextProv.protocol);
                                    if (!allowed.some((o) => o.id === (sd.image_dialect || "auto"))) {
                                      patch.image_dialect = "auto";
                                    }
                                  }
                                  if ((def.id === "laser_feedback" || def.id === "voice_jev") && nextProv) {
                                    const curModel = String(sd.model_id || "").trim();
                                    if (nextProv.protocol === "typesafe" && (!curModel || curModel.startsWith("typesafe/"))) {
                                      patch.model_id = DEFAULT_TYPESAFE_JEV_MODEL;
                                    } else if (nextProv.protocol === "openrouter" && (!curModel || /^jev-/i.test(curModel))) {
                                      patch.model_id = DEFAULT_JEV_MODEL;
                                    }
                                  }
                                  if (nextProv) {
                                    const nextVoiceModel = nextModelForVoiceProtocolSwitch(
                                      def.id,
                                      selectedProv?.protocol || "",
                                      nextProv.protocol,
                                      sd.model_id,
                                    );
                                    if (nextVoiceModel !== null) {
                                      patch.model_id = nextVoiceModel;
                                    }
                                  }
                                  updateSlotDraft(def.id, patch);
                                }}
                              >
                                <option value="">请选择账号…</option>
                                {unknownSelectedProvider ? (
                                  <option value={sd.provider_id}>未知账号（{sd.provider_id}，请重选）</option>
                                ) : null}
                                {incompatibleSelectedProvider ? (
                                  <option value={selectedProv.id}>{selectedProv.name}（不支持此功能）</option>
                                ) : null}
                                {eligibleProviders.map((p) => (
                                  <option key={p.id} value={p.id}>
                                    {p.name}{p.enabled ? "" : "（已停用）"}
                                  </option>
                                ))}
                              </select>
                              <input
                                type="text"
                                id={`ai-slot-model-${def.id}`}
                                list={listId}
                                value={sd.model_id || ""}
                                placeholder={
                                  (def.id === "laser_feedback" || def.id === "voice_jev") && selectedProv?.protocol === "typesafe"
                                    ? "填写或选择模型 ID（如 jev-latest）"
                                    : (def.id === "laser_feedback" || def.id === "voice_jev") && selectedProv?.protocol === "openrouter"
                                      ? "填写或选择模型 ID（如 typesafe/jev-1.14）"
                                      : "填写或选择模型 ID"
                                }
                                disabled={Boolean(busy)}
                                onChange={(e) => updateSlotDraft(def.id, { model_id: e.target.value })}
                              />
                              <datalist id={listId}>
                                {primaryCandidates.map((m) => <option key={m.id} value={m.id}>{m.label}</option>)}
                              </datalist>
                            </>
                          ) : null}
                        </div>

                        {sd.mode === "registry_ref" && def.supportsEditModel ? (
                          <div className="ai-registry-slot-controls">
                            <input
                              type="text"
                              id={`ai-slot-edit-model-${def.id}`}
                              list={editListId}
                              value={sd.edit_model_id || ""}
                              placeholder="改图模型（留空同生图模型）"
                              disabled={Boolean(busy)}
                              onChange={(e) => updateSlotDraft(def.id, { edit_model_id: e.target.value })}
                            />
                            <datalist id={editListId}>
                              {editCandidates.map((m) => <option key={m.id} value={m.id}>{m.label}</option>)}
                            </datalist>
                            {def.id === "draw_image" && selectedProv ? (
                              <select
                                className="select-input"
                                id={`ai-slot-dialect-${def.id}`}
                                aria-label="生图协议方言"
                                value={sd.image_dialect || "auto"}
                                disabled={Boolean(busy)}
                                onChange={(e) => updateSlotDraft(def.id, { image_dialect: e.target.value })}
                              >
                                {allowedImageDialectsForProtocol(selectedProv.protocol).map((opt) => (
                                  <option key={opt.id} value={opt.id}>{opt.label}</option>
                                ))}
                              </select>
                            ) : null}
                          </div>
                        ) : null}

                        {sd.mode === "registry_ref" && def.supportsVoiceExtras ? (() => {
                          const ttsSpeedFixed = Boolean(
                            selectedProv?.protocol === "dashscope"
                            && isDashscopeMultimodalTtsModel(sd.model_id),
                          );
                          const voicePlaceholder = selectedProv?.protocol === "dashscope"
                            ? "音色（默认 Cherry）"
                            : selectedProv?.protocol === "doubao_ws"
                              ? "音色（如 zh_female_vv_uranus_bigtts）"
                              : selectedProv?.protocol === "edge_tts"
                                ? "音色（如 zh-CN-XiaoxiaoNeural）"
                                : selectedProv?.protocol === "gpt_sovits"
                                  ? "服务端参考音频路径（IndexTTS 可填 default）"
                                  : "音色（默认 alloy）";
                          return (
                            <>
                              <div className="ai-registry-slot-controls">
                                <input
                                  type="text"
                                  id={`ai-slot-voice-${def.id}`}
                                  value={sd.voice || ""}
                                  placeholder={voicePlaceholder}
                                  disabled={Boolean(busy)}
                                  onChange={(e) => updateSlotDraft(def.id, { voice: e.target.value })}
                                />
                                <input
                                  type="number"
                                  step="0.1"
                                  min="0.5"
                                  max="2.0"
                                  id={`ai-slot-speed-${def.id}`}
                                  value={sd.speed || ""}
                                  placeholder={ttsSpeedFixed ? "当前模型固定语速" : "语速（0.5~2.0）"}
                                  title={ttsSpeedFixed ? "该模型仅支持系统音色，语速调节与声音克隆不生效" : undefined}
                                  disabled={Boolean(busy) || ttsSpeedFixed}
                                  onChange={(e) => updateSlotDraft(def.id, { speed: e.target.value })}
                                />
                              </div>
                              {def.id === "voice_tts" && selectedProv?.protocol === "gpt_sovits" ? (
                                <div className="ai-registry-slot-controls">
                                  <input
                                    type="text"
                                    id={`ai-slot-prompt-text-${def.id}`}
                                    aria-label="参考原话"
                                    value={sd.prompt_text || ""}
                                    placeholder={
                                      String(sd.model_id || "").trim().toLowerCase() === "indextts"
                                        ? "参考原话（可选，IndexTTS 可留空）"
                                        : "参考原话（可选，填参考音频里说的那句话）"
                                    }
                                    disabled={Boolean(busy)}
                                    onChange={(e) => updateSlotDraft(def.id, { prompt_text: e.target.value })}
                                  />
                                </div>
                              ) : null}
                              {ttsSpeedFixed ? (
                                <p className="draw-ai-muted" id={`ai-slot-tts-note-${def.id}`} role="note">
                                  该模型仅支持系统音色，语速调节不生效，且不支持声音克隆。
                                </p>
                              ) : null}
                            </>
                          );
                        })() : null}

                        {supportsFallback && sd.mode === "registry_ref" ? (
                          <details
                            className="ai-registry-fallback-fold"
                            open={Boolean(sd.fallback_provider_id)}
                          >
                            <summary>失败时自动换备用（可选）</summary>
                            <div className="ai-registry-fallback-body" data-fallback-slot={def.id}>
                              <div className="ai-registry-slot-controls">
                                <select
                                  className="select-input"
                                  id={`ai-slot-fallback-provider-${def.id}`}
                                  aria-label={`${def.label}备用账号`}
                                  value={sd.fallback_provider_id || ""}
                                  disabled={Boolean(busy)}
                                  onChange={(e) => updateSlotDraft(def.id, {
                                    fallback_provider_id: e.target.value,
                                    fallback_model_id: e.target.value ? sd.fallback_model_id : "",
                                    fallback_cloud_egress_confirmed: false,
                                  })}
                                >
                                  <option value="">不设备用</option>
                                  {eligibleProviders.map((p) => (
                                    <option key={p.id} value={p.id}>
                                      备用：{p.name}{p.enabled ? "" : "（已停用）"}
                                    </option>
                                  ))}
                                </select>
                                {sd.fallback_provider_id ? (
                                  <>
                                    <input
                                      type="text"
                                      id={`ai-slot-fallback-model-${def.id}`}
                                      list={fbListId}
                                      value={sd.fallback_model_id || ""}
                                      placeholder="备用模型 ID"
                                      disabled={Boolean(busy)}
                                      onChange={(e) => updateSlotDraft(def.id, { fallback_model_id: e.target.value })}
                                    />
                                    <datalist id={fbListId}>
                                      {fallbackCandidates.map((m) => <option key={m.id} value={m.id}>{m.label}</option>)}
                                    </datalist>
                                  </>
                                ) : null}
                              </div>
                              {needsCloudEgressConfirm ? (
                                <label className="checkbox-row draw-label">
                                  <input
                                    type="checkbox"
                                    id={`ai-slot-fallback-egress-${def.id}`}
                                    checked={Boolean(sd.fallback_cloud_egress_confirmed)}
                                    disabled={Boolean(busy)}
                                    onChange={(e) => updateSlotDraft(def.id, { fallback_cloud_egress_confirmed: e.target.checked })}
                                  />
                                  允许本机主模型失败时切往云端备用（对话或微调内容将发往云端）
                                </label>
                              ) : null}
                            </div>
                          </details>
                        ) : null}

                        {showReasoningHint ? (
                          <p className="draw-ai-muted" id="ai-slot-reasoning-hint" role="note">
                            提示：当前所选为深度思考模型，画板一句话微调有 15 秒上限，建议优先选择快响应对话模型。
                          </p>
                        ) : null}
                        {unknownSelectedProvider ? (
                          <p className="wb-stale-notice" role="note">原绑定账号已不存在，系统不会自动改指其他账号，请手动重选。</p>
                        ) : null}
                        {incompatibleSelectedProvider ? (
                          <p className="wb-stale-notice" id={`ai-slot-incompatible-hint-${def.id}`} role="note">
                            {def.id === "voice_asr" && selectedProv?.protocol === "dashscope"
                              ? "阿里云百炼不提供 /audio/transcriptions 识别接口；请改选支持该接口的 OpenAI 兼容服务商、本机网关，或在语音中心启用本地识别。"
                              : `当前功能不支持「${selectedProv?.name || selectedProv?.protocol}」的接口协议，请改选其他账号。`}
                          </p>
                        ) : null}

                        <div className="draw-ai-actions">
                          <button
                            type="button"
                            id={`ai-slot-save-${def.id}`}
                            className="primary-button"
                            disabled={Boolean(busy) || unknownSelectedProvider || incompatibleSelectedProvider}
                            onClick={() => saveSlot(def)}
                          >
                            {busy === `slot-${def.id}` ? "保存中…" : "保存"}
                          </button>
                          {isDirty ? (
                            <button
                              type="button"
                              id={`ai-slot-reset-${def.id}`}
                              className="btn btn-ghost"
                              disabled={Boolean(busy)}
                              onClick={() => resetSlotDraft(def)}
                            >
                              取消修改
                            </button>
                          ) : null}
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          );
        })}
      </section>
    </div>
  );
}

/** 在「模型设置」页顶部展示当前画板生图/改图/文本槽位的统一账号就绪摘要（仅当任一槽位绑定到统一账号或异常时显示）。 */
export function DrawAiRegistryChannelBanner({ status, onOpenRegistry, onEnableDrawAi }) {
  const masterDisabled = Boolean(status?.settings != null && !status.settings.enabled);
  const channels = [
    { key: "draw_image", label: "生图", data: status?.draw_image },
    { key: "draw_edit", label: "改图", data: status?.draw_edit },
    { key: "draw_text", label: "文本与微调", data: status?.draw_text },
  ].filter((item) => item.data && (item.data.binding_mode === "registry_ref" || item.data.readiness === "invalid"));

  if (channels.length === 0) return null;

  const formatReadiness = (data) => {
    if (masterDisabled && data.readiness === "ready") {
      return "已绑定（待开启下方 AI 生图总开关）";
    }
    return READINESS_LABELS[data.readiness] || data.readiness;
  };

  return (
    <div className="ai-registry-banner" id="draw-ai-registry-banner" role="status">
      <div className="ai-registry-banner-rows">
        {channels.map(({ key, label, data }) => (
          <div key={key} className="ai-registry-banner-row" data-channel-key={key}>
            <strong>{label}：</strong>
            <span>
              {data.provider_name || data.provider_id || "统一账号"}
              {data.model ? ` · ${data.model}` : ""}
              {` · ${formatReadiness(data)}`}
              {data.reason ? `（${data.reason}）` : ""}
            </span>
          </div>
        ))}
      </div>
      {(masterDisabled && onEnableDrawAi) || onOpenRegistry ? (
        <div className="draw-ai-actions">
          {masterDisabled && onEnableDrawAi ? (
            <button type="button" id="draw-ai-banner-enable-btn" className="btn btn-ghost" onClick={onEnableDrawAi}>
              立即开启总开关
            </button>
          ) : null}
          {onOpenRegistry ? (
            <button type="button" id="draw-ai-open-registry-btn" className="btn btn-ghost" onClick={onOpenRegistry}>
              管理账号与模型
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
