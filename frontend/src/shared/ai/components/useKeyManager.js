// KeyManagerDrawer 业务逻辑钩子：供应商增删改查、测连中止、能力修改、清理旧密钥与模型能力目录同步。
import { useEffect, useMemo, useRef, useState } from "react";
import { showConfirm } from "../../../ui/appDialog.js";
import {
  AI_SLOT_DEFS,
  aiProviderErrorMessage,
  cleanupLegacySecrets,
  deleteAiProvider,
  deleteAiProviderModel,
  isRegistryConflict,
  protocolSupportsHttpTest,
  providerModelRefreshSummary,
  providerUsedSlots,
  refreshAiProviderModels,
  testAiProvider,
  updateAiProvider,
  upsertAiProviderModel,
} from "../aiProviders.js";
import { FALLBACK_AI_CATALOG } from "../aiCatalog.js";
import { getAiRegistryState, useAiRegistry } from "../aiRegistryStore.js";
import { confirmDeleteProvider } from "./confirmDeleteProvider.js";

export function collectProviderActiveModelIds(snapshot, providerId) {
  if (!snapshot?.slots || !providerId) return [];
  const ids = [];
  const seen = new Set();
  const push = (id) => {
    const clean = String(id || "").trim();
    if (clean && !seen.has(clean)) {
      seen.add(clean);
      ids.push(clean);
    }
  };
  for (const def of AI_SLOT_DEFS) {
    const b = snapshot.slots[def.id];
    if (!b || b.mode !== "registry_ref") continue;
    if (b.provider_id === providerId) {
      push(b.model_id);
      if (def.id === "draw_image" && b.extras?.edit_model_id) {
        push(b.extras.edit_model_id);
      }
    }
    if (b.fallback?.provider_id === providerId) {
      push(b.fallback.model_id);
    }
  }
  return ids;
}

function formatCatalogCheckedTime(ms) {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms <= 0) return "";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function formatCatalogSyncError(res) {
  const code = res?.errorCode || "";
  const raw = String(res?.error || "").trim();
  if (code === "model_catalog_sync_busy") {
    const base = raw || "目录正在更新中，请稍后再试";
    return base.includes("继续沿用本地目录") ? base : `${base}，继续沿用本地目录`;
  }
  if (code === "draw_ai_cancelled") {
    return "已取消更新，继续沿用本地目录";
  }
  const clean = raw.replace(/^(?:更新模型目录失败|更新失败)[：:]\s*/u, "").trim() || "暂时无法获取最新模型目录";
  return clean.includes("继续沿用本地目录") ? clean : `更新失败：${clean}，继续沿用本地目录`;
}

export function useKeyManager({ disabled = false, openAdd = false, onChanged }) {
  const {
    snapshot,
    catalog,
    modelCatalogStatus,
    modelCatalogSyncing,
    loading,
    error: storeError,
    forbidden,
    refresh,
    refreshModelCatalogStatus,
    updateModelCatalogAutoSync,
    syncModelCatalogAndRefresh,
    applyMutationResult,
  } = useAiRegistry({ enabled: !disabled });

  const [addMode, setAddMode] = useState(Boolean(openAdd));
  const [expandedModelsProviderId, setExpandedModelsProviderId] = useState("");
  const [modelSearch, setModelSearch] = useState("");
  const [modelCapFilter, setModelCapFilter] = useState("all");
  const [makerManualByProvider, setMakerManualByProvider] = useState({});
  const [editingCapKey, setEditingCapKey] = useState("");
  const [manualModelInputs, setManualModelInputs] = useState({});
  const [busyTag, setBusyTag] = useState("");
  const [statusMsg, setStatusMsg] = useState("");
  const [errorMsg, setErrorMsg] = useState("");
  const [catalogToggleBusy, setCatalogToggleBusy] = useState(false);
  const [catalogFeedback, setCatalogFeedback] = useState(null);
  const [flashKeyProviderId, setFlashKeyProviderId] = useState("");
  const [testResults, setTestResults] = useState({});
  const [testingProviderId, setTestingProviderId] = useState("");

  const flashTimerRef = useRef(null);
  const mountedRef = useRef(true);
  const providerTestGenRef = useRef(0);
  const providerTestAbortRef = useRef(null);

  const isReadonly = Boolean(disabled || forbidden);
  const effectiveAddMode = Boolean(addMode && !isReadonly);
  const effectiveCatalog = catalog || FALLBACK_AI_CATALOG;
  const providers = useMemo(
    () => (Array.isArray(snapshot?.providers) ? snapshot.providers : []),
    [snapshot?.providers],
  );
  const revision = Number.isSafeInteger(snapshot?.registry_revision) ? snapshot.registry_revision : 0;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      providerTestGenRef.current += 1;
      const ctrl = providerTestAbortRef.current;
      providerTestAbortRef.current = null;
      ctrl?.abort();
      if (flashTimerRef.current) clearTimeout(flashTimerRef.current);
    };
  }, []);

  useEffect(() => {
    if (isReadonly) return;
    void refreshModelCatalogStatus();
  }, [isReadonly, refreshModelCatalogStatus]);

  useEffect(() => {
    if (openAdd && !isReadonly) setAddMode(true);
  }, [openAdd, isReadonly]);

  const handleMutationError = async (res, prefix) => {
    if (isRegistryConflict(res)) {
      await refresh({ silent: true });
      setErrorMsg("配置已在其他位置更新，已自动刷新最新状态，请重试。");
      return;
    }
    setErrorMsg(`${prefix}：${aiProviderErrorMessage(res)}`);
  };

  const runAction = async (tag, fn) => {
    setBusyTag(tag);
    setErrorMsg("");
    try {
      return await fn();
    } finally {
      setBusyTag("");
    }
  };

  const syncMutation = async (res) => {
    const snap = await applyMutationResult(res, { sync: true });
    onChanged?.(snap);
    return snap;
  };

  const handleEnableProvider = async (provider) => {
    if (isReadonly) return;
    await runAction(`enable-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, {
        name: provider.name,
        protocol: provider.protocol,
        gateway_preset: provider.gateway_preset ?? null,
        enabled: true,
        base_url: provider.base_url,
        key_requirement: provider.key_requirement,
        key_action: { action: "keep" },
        ...(provider.vendor_id ? { vendor_id: provider.vendor_id } : {}),
        ...(provider.vendor_id && provider.region_id ? { region_id: provider.region_id } : {}),
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "启用失败");
        return;
      }
      await syncMutation(res);
      setStatusMsg(`已启用「${provider.name}」`);
    });
  };

  const handleReplaceKey = async (provider, rawKey) => {
    if (isReadonly) return false;
    return runAction(`key-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, {
        name: provider.name,
        protocol: provider.protocol,
        gateway_preset: provider.gateway_preset ?? null,
        enabled: provider.enabled,
        base_url: provider.base_url,
        key_requirement: provider.key_requirement,
        key_action: { action: "set", value: rawKey },
        ...(provider.vendor_id ? { vendor_id: provider.vendor_id } : {}),
        ...(provider.vendor_id && provider.region_id ? { region_id: provider.region_id } : {}),
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "替换密钥失败");
        return false;
      }
      await syncMutation(res);
      setFlashKeyProviderId(provider.id);
      if (flashTimerRef.current) clearTimeout(flashTimerRef.current);
      flashTimerRef.current = setTimeout(() => setFlashKeyProviderId(""), 2200);
      setStatusMsg(`「${provider.name}」密钥已替换并同步生效`);
      return true;
    });
  };

  const handleClearKey = async (provider) => {
    if (isReadonly) return;
    const ok = await showConfirm(
      `确认清空「${provider.name}」已存密钥并改为免密运行吗？`,
      { title: "清空密钥", tone: "warning", confirmText: "清空", cancelText: "取消", defaultFocus: "cancel" },
    );
    if (!ok) return;
    await runAction(`clear-key-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, {
        name: provider.name,
        protocol: provider.protocol,
        gateway_preset: provider.gateway_preset ?? null,
        enabled: provider.enabled,
        base_url: provider.base_url,
        key_requirement: "optional",
        key_action: { action: "clear" },
        ...(provider.vendor_id ? { vendor_id: provider.vendor_id } : {}),
        ...(provider.vendor_id && provider.region_id ? { region_id: provider.region_id } : {}),
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "清空密钥失败");
        return;
      }
      await syncMutation(res);
      setStatusMsg(`已清空「${provider.name}」密钥`);
    });
  };

  const handleDeleteProvider = async (provider) => {
    if (isReadonly) return;
    const used = providerUsedSlots(snapshot, provider.id);
    if (!(await confirmDeleteProvider(provider, used))) return;
    await runAction(`del-${provider.id}`, async () => {
      const res = await deleteAiProvider(provider.id, revision, { unbindInUse: used.length > 0 });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "删除服务商失败");
        return;
      }
      if (expandedModelsProviderId === provider.id) setExpandedModelsProviderId("");
      await syncMutation(res);
      setStatusMsg(`已删除「${provider.name}」`);
    });
  };

  const handleRefreshModels = async (provider) => {
    if (isReadonly) return;
    await runAction(`refresh-${provider.id}`, async () => {
      const res = await refreshAiProviderModels(provider.id);
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "刷新模型失败");
        return;
      }
      await syncMutation(res);
      setStatusMsg(`「${provider.name}」${providerModelRefreshSummary(provider.protocol, res.data.result)}`);
    });
  };

  const handleTestProvider = async (provider) => {
    if (isReadonly || !provider || !protocolSupportsHttpTest(provider.protocol)) return;
    if (testingProviderId === provider.id) {
      providerTestGenRef.current += 1;
      const ctrl = providerTestAbortRef.current;
      providerTestAbortRef.current = null;
      ctrl?.abort();
      setTestingProviderId("");
      setTestResults((prev) => ({ ...prev, [provider.id]: { ok: false, text: "已停止检查" } }));
      return;
    }
    if (!provider.enabled) return;
    const prevCtrl = providerTestAbortRef.current;
    const controller = new AbortController();
    providerTestAbortRef.current = controller;
    const gen = ++providerTestGenRef.current;
    setTestingProviderId(provider.id);
    setErrorMsg("");
    prevCtrl?.abort();
    try {
      const res = await testAiProvider({ provider_id: provider.id }, { signal: controller.signal });
      if (!mountedRef.current || gen !== providerTestGenRef.current || controller.signal.aborted) return;
      if (!res.ok || !res.data?.success) {
        setTestResults((prev) => ({ ...prev, [provider.id]: { ok: false, text: aiProviderErrorMessage(res) } }));
        return;
      }
      const r = res.data.result || {};
      setTestResults((prev) => ({
        ...prev,
        [provider.id]: {
          ok: true,
          text: `${r.message || "账号检查通过，未测试具体模型"}（${r.elapsed_ms ?? 0} ms）`,
        },
      }));
    } finally {
      if (providerTestAbortRef.current === controller && mountedRef.current) {
        providerTestAbortRef.current = null;
        setTestingProviderId("");
      }
    }
  };

  const handleUpdateModelCaps = async (provider, model, nextOverrides) => {
    if (isReadonly) return;
    await runAction(`cap-${provider.id}-${model.id}`, async () => {
      const res = await upsertAiProviderModel(provider.id, model.id, {
        display_name: model.display_name ?? null,
        capability_overrides: nextOverrides,
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "更新模型能力失败");
        return;
      }
      await syncMutation(res);
    });
  };

  const handleAddManualModel = async (provider) => {
    if (isReadonly) return;
    const mid = String(manualModelInputs[provider.id] || "").trim();
    if (!mid) return;
    await runAction(`add-model-${provider.id}`, async () => {
      const res = await upsertAiProviderModel(provider.id, mid, {
        display_name: null,
        capability_overrides: provider.protocol === "typesafe" ? [] : ["chat"],
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "添加模型失败");
        return;
      }
      setManualModelInputs((prev) => ({ ...prev, [provider.id]: "" }));
      await syncMutation(res);
      setStatusMsg(`已为「${provider.name}」添加模型 ${mid}`);
    });
  };

  const handleDeleteModel = async (provider, model) => {
    if (isReadonly) return;
    const ok = await showConfirm(
      `确认从「${provider.name}」的模型列表里移除 ${model.id} 吗？`,
      { title: "移除模型", tone: "warning", confirmText: "移除", cancelText: "取消", defaultFocus: "cancel" },
    );
    if (!ok) return;
    await runAction(`del-model-${provider.id}-${model.id}`, async () => {
      const res = await deleteAiProviderModel(provider.id, model.id, revision);
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "移除模型失败");
        return;
      }
      await syncMutation(res);
      setStatusMsg(`已移除模型 ${model.id}`);
    });
  };

  const handleCleanupLegacy = async () => {
    if (isReadonly) return;
    const ok = await showConfirm(
      "将永久删除历史版本的旧模型密钥（画板、Jev 与语音独立旧密钥）。当前已配置的服务商密钥不受影响，确认清理吗？",
      {
        title: "清理旧密钥",
        tone: "warning",
        danger: true,
        confirmText: "清理旧密钥",
        cancelText: "取消",
        defaultFocus: "cancel",
      },
    );
    if (!ok) return;
    await runAction("cleanup-legacy", async () => {
      const res = await cleanupLegacySecrets({ expectedRegistryRevision: revision });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "清理旧密钥失败");
        return;
      }
      const deleted = res.data?.result?.deleted_secret_names || [];
      await syncMutation(res);
      setStatusMsg(deleted.length > 0 ? `已清理 ${deleted.length} 项旧密钥` : "没有可清理的旧密钥");
    });
  };

  const effectiveCatalogStatus = useMemo(() => {
    if (modelCatalogStatus) return modelCatalogStatus;
    const meta = snapshot?.model_catalog_meta;
    if (!meta || typeof meta !== "object") return null;
    const generatedAt = typeof meta.generated_at === "string" ? meta.generated_at.trim() : "";
    const hasCount = typeof meta.model_count === "number" && Number.isFinite(meta.model_count) && meta.model_count >= 0;
    if (!generatedAt && !hasCount) return null;
    return {
      auto_sync_enabled: true,
      source: typeof meta.source === "string" && meta.source.trim() ? meta.source.trim() : "models.dev",
      generated_at: generatedAt,
      model_count: hasCount ? meta.model_count : 0,
      is_synced: Boolean(meta.is_synced),
      has_etag: false,
    };
  }, [modelCatalogStatus, snapshot?.model_catalog_meta]);

  const catalogSummaryText = useMemo(() => {
    const parts = ["模型能力目录"];
    const rawDate = typeof effectiveCatalogStatus?.generated_at === "string" ? effectiveCatalogStatus.generated_at.trim() : "";
    if (rawDate) parts.push(/^\d{4}-\d{2}-\d{2}/.test(rawDate) ? rawDate.slice(0, 10) : rawDate);
    if (typeof effectiveCatalogStatus?.model_count === "number" && Number.isFinite(effectiveCatalogStatus.model_count) && effectiveCatalogStatus.model_count >= 0) {
      parts.push(`${effectiveCatalogStatus.model_count} 个模型`);
    }
    return parts.join(" · ");
  }, [effectiveCatalogStatus]);

  const lastCheckedLabel = useMemo(
    () => formatCatalogCheckedTime(effectiveCatalogStatus?.last_checked_at_ms),
    [effectiveCatalogStatus?.last_checked_at_ms],
  );
  const autoSyncEnabled = effectiveCatalogStatus ? Boolean(effectiveCatalogStatus.auto_sync_enabled) : true;
  const isCatalogSyncing = Boolean(modelCatalogSyncing);
  const catalogControlsDisabled = Boolean(isReadonly || isCatalogSyncing || catalogToggleBusy);

  const handleToggleCatalogAutoSync = async (nextEnabled) => {
    if (catalogControlsDisabled) return;
    setCatalogToggleBusy(true);
    setCatalogFeedback(null);
    try {
      const res = await updateModelCatalogAutoSync(Boolean(nextEnabled));
      if (!mountedRef.current) return;
      if (!res?.ok) {
        setCatalogFeedback({ tone: "warn", text: `保存自动更新设置失败：${res?.error || "请稍后重试"}` });
        return;
      }
      setCatalogFeedback({
        tone: "ok",
        text: nextEnabled ? "已开启每 24 小时自动更新模型目录" : "已关闭自动更新，仅在手动点击时更新",
      });
    } finally {
      if (mountedRef.current) setCatalogToggleBusy(false);
    }
  };

  const handleSyncCatalogNow = async () => {
    if (catalogControlsDisabled) return;
    setCatalogFeedback(null);
    const res = await syncModelCatalogAndRefresh();
    if (!mountedRef.current) return;
    if (!res?.ok) {
      setCatalogFeedback({ tone: "warn", text: formatCatalogSyncError(res) });
      return;
    }
    if (res.outcome === "updated") {
      const count = res.status?.model_count ?? effectiveCatalogStatus?.model_count;
      const text = typeof count === "number" && Number.isFinite(count)
        ? `已更新至最新目录（${count} 个模型），各页模型能力已自动刷新`
        : "已更新至最新目录，各页模型能力已自动刷新";
      setCatalogFeedback({ tone: "ok", text });
      onChanged?.(getAiRegistryState().snapshot);
    } else if (res.outcome === "not_modified") {
      setCatalogFeedback({ tone: "ok", text: "已是最新目录，无需重复下载" });
    } else if (res.outcome === "kept_builtin_newer") {
      setCatalogFeedback({ tone: "ok", text: "当前内置目录已最新" });
    } else {
      setCatalogFeedback({ tone: "ok", text: "模型能力目录检查完成" });
    }
  };

  return {
    snapshot,
    loading,
    refresh,
    storeError,
    forbidden,
    isReadonly,
    effectiveAddMode,
    effectiveCatalog,
    providers,
    addMode,
    setAddMode,
    expandedModelsProviderId,
    setExpandedModelsProviderId,
    modelSearch,
    setModelSearch,
    modelCapFilter,
    setModelCapFilter,
    makerManualByProvider,
    setMakerManualByProvider,
    editingCapKey,
    setEditingCapKey,
    manualModelInputs,
    setManualModelInputs,
    busyTag,
    statusMsg,
    setStatusMsg,
    errorMsg,
    setErrorMsg,
    flashKeyProviderId,
    testResults,
    testingProviderId,
    syncMutation,
    handleEnableProvider,
    handleReplaceKey,
    handleClearKey,
    handleDeleteProvider,
    handleRefreshModels,
    handleTestProvider,
    handleUpdateModelCaps,
    handleAddManualModel,
    handleDeleteModel,
    handleCleanupLegacy,
    effectiveCatalogStatus,
    catalogSummaryText,
    lastCheckedLabel,
    autoSyncEnabled,
    isCatalogSyncing,
    catalogControlsDisabled,
    catalogFeedback,
    handleToggleCatalogAutoSync,
    handleSyncCatalogNow,
  };
}
