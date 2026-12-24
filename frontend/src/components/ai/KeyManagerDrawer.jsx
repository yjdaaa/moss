// 全局右侧滑出「模型与密钥」总管抽屉（Neon 曜石质感）：
// 供「偏好设置 › 模型与密钥」与各页原地配置器底部「管理全部密钥与服务商 ›」统一唤起；
// 任意操作后通过 aiRegistryStore 立即同步全站已挂载页面。
import React, { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertTriangle,
  ArrowLeft,
  CheckCircle2,
  ChevronRight,
  Info,
  Layers,
  Plus,
  RefreshCw,
  Search,
  ShieldAlert,
  SlidersHorizontal,
  Trash2,
  Wifi,
  X,
} from "lucide-react";
import { showConfirm } from "../../appDialog.js";
import {
  AI_CAPABILITY_KEYS,
  AI_CAPABILITY_LABELS,
  AI_SLOT_DEFS,
  DRAWER_CAP_FILTERS,
  aiProtocolInfo,
  aiProviderErrorMessage,
  cleanupLegacySecrets,
  compactModelCapTags,
  deleteAiProvider,
  deleteAiProviderModel,
  effectiveModelCapabilities,
  formatContextWindow,
  groupModelsByMaker,
  inferModelMaker,
  isJevModelId,
  isProviderAllowedForSlot,
  isRegistryConflict,
  localGatewayPresetInfo,
  modelFullCapSummary,
  modelMatchesDrawerCapFilter,
  modelShortDisplayName,
  protocolIsKeyless,
  protocolSupportsHttpTest,
  protocolUsesStaticModelPresets,
  providerModelRefreshSummary,
  providerUsedSlots,
  refreshAiProviderModels,
  resolveProviderVendorId,
  testAiProvider,
  updateAiProvider,
  upsertAiProviderModel,
} from "../../aiProviders.js";
import { FALLBACK_AI_CATALOG } from "../../aiCatalog.js";
import {
  closeKeyManagerDrawer,
  getAiRegistryState,
  useAiRegistry,
  useKeyManagerDrawerState,
} from "../../aiRegistryStore.js";
import {
  ModelCapabilityEditor,
  VendorConnectFlow,
  findBrokenSlotsForModel,
} from "./InlineSlotConfigurator.jsx";
import { InlineKeyReplaceRow } from "./InlineKeyReplaceRow.jsx";
import { VendorMark } from "./VendorMark.jsx";
import { ModelMakerGroups } from "./ModelMakerGroups.jsx";

function collectProviderActiveModelIds(snapshot, providerId) {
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

function KeyManagerDrawerBody({
  disabled = false,
  focusProviderId = "",
  openAdd = false,
  onClose,
  onJumpToSlot,
  onChanged,
}) {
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
  const drawerRef = useRef(null);
  const closeBtnRef = useRef(null);
  const flashTimerRef = useRef(null);
  const mountedRef = useRef(true);
  const providerTestGenRef = useRef(0);
  const providerTestAbortRef = useRef(null);
  const [testingProviderId, setTestingProviderId] = useState("");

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

  // 打开抽屉时设置初始焦点，并支持 Esc 键关闭（当 AppDialog 确认弹窗在顶层时把 Esc 让给确认弹窗）
  useEffect(() => {
    if (typeof document === "undefined" || typeof window === "undefined") return undefined;
    const prevFocus = document.activeElement;
    const timer = window.setTimeout(() => {
      if (focusProviderId) {
        const card = drawerRef.current?.querySelector?.(`[data-km-provider-id="${focusProviderId}"]`);
        card?.scrollIntoView?.({ block: "nearest", behavior: "smooth" });
      }
      closeBtnRef.current?.focus?.();
    }, 30);

    const onKeyDown = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key !== "Escape") return;
      if (document.querySelector('[data-testid="app-dialog"]')) return;
      e.preventDefault();
      onClose?.();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("keydown", onKeyDown);
      if (prevFocus && typeof prevFocus.focus === "function" && document.contains(prevFocus)) {
        prevFocus.focus();
      }
    };
  }, [focusProviderId, onClose]);

  useEffect(() => {
    if (openAdd && !isReadonly) {
      setAddMode(true);
    }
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

  const handleToggleEnabled = async (provider) => {
    if (isReadonly) return;
    const nextEnabled = !provider.enabled;
    const used = providerUsedSlots(snapshot, provider.id);
    if (!nextEnabled && used.length > 0) {
      const names = [...new Set(used.map((u) => u.label))].join(" / ");
      const ok = await showConfirm(
        `停用「${provider.name}」后，「${names}」会暂停使用，直到更换其他服务商或重新启用。确认停用吗？`,
        {
          title: `停用 ${provider.name}`,
          tone: "warning",
          confirmText: "停用",
          cancelText: "取消",
          defaultFocus: "cancel",
        },
      );
      if (!ok) return;
    }
    await runAction(`toggle-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, {
        name: provider.name,
        protocol: provider.protocol,
        gateway_preset: provider.gateway_preset ?? null,
        enabled: nextEnabled,
        base_url: provider.base_url,
        key_requirement: provider.key_requirement,
        key_action: { action: "keep" },
        ...(provider.vendor_id ? { vendor_id: provider.vendor_id } : {}),
        ...(provider.vendor_id && provider.region_id ? { region_id: provider.region_id } : {}),
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, nextEnabled ? "启用失败" : "停用失败");
        return;
      }
      await syncMutation(res);
      setStatusMsg(`已${nextEnabled ? "启用" : "停用"}「${provider.name}」`);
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
    const ok = await showConfirm(
      `确认删除「${provider.name}」及已保存的密钥吗？删除后无法恢复。`,
      {
        title: `删除 ${provider.name}`,
        tone: "warning",
        danger: true,
        confirmText: "删除",
        cancelText: "取消",
        defaultFocus: "cancel",
      },
    );
    if (!ok) return;
    await runAction(`del-${provider.id}`, async () => {
      const res = await deleteAiProvider(provider.id, revision);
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
      setTestResults((prev) => ({
        ...prev,
        [provider.id]: { ok: false, text: "已停止检查" },
      }));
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
      const res = await testAiProvider(
        { provider_id: provider.id },
        { signal: controller.signal },
      );
      if (!mountedRef.current || gen !== providerTestGenRef.current || controller.signal.aborted) return;
      if (!res.ok || !res.data?.success) {
        setTestResults((prev) => ({
          ...prev,
          [provider.id]: { ok: false, text: aiProviderErrorMessage(res) },
        }));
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

  const keyedCount = providers.filter((p) => p.has_key).length;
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
    const rawDate = typeof effectiveCatalogStatus?.generated_at === "string"
      ? effectiveCatalogStatus.generated_at.trim()
      : "";
    if (rawDate) {
      parts.push(/^\d{4}-\d{2}-\d{2}/.test(rawDate) ? rawDate.slice(0, 10) : rawDate);
    }
    if (
      typeof effectiveCatalogStatus?.model_count === "number"
      && Number.isFinite(effectiveCatalogStatus.model_count)
      && effectiveCatalogStatus.model_count >= 0
    ) {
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
        setCatalogFeedback({
          tone: "warn",
          text: `保存自动更新设置失败：${res?.error || "请稍后重试"}`,
        });
        return;
      }
      setCatalogFeedback({
        tone: "ok",
        text: nextEnabled
          ? "已开启每 24 小时自动更新模型目录"
          : "已关闭自动更新，仅在手动点击时更新",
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
      setCatalogFeedback({
        tone: "warn",
        text: formatCatalogSyncError(res),
      });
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

  return (
    <div className="ai-km-root" data-testid="key-manager-drawer-root">
      <div className="ai-km-scrim" onClick={onClose} aria-hidden="true" />
      <aside
        ref={drawerRef}
        className="ai-km-drawer"
        role="dialog"
        aria-modal="true"
        aria-label={effectiveAddMode ? "添加服务商" : "模型与密钥"}
      >
        <header className="ai-km-head">
          {effectiveAddMode ? (
            <button
              type="button"
              className="ai-inline-icon-btn"
              aria-label="返回列表"
              onClick={() => {
                setAddMode(false);
                setErrorMsg("");
              }}
            >
              <ArrowLeft size={16} aria-hidden="true" />
            </button>
          ) : null}
          <div className="ai-km-head-title-wrap">
            <h2 className="ai-km-title">{effectiveAddMode ? "添加服务商" : "模型与密钥"}</h2>
            {!effectiveAddMode ? (
              <span className="ai-km-head-summary">
                {providers.length > 0
                  ? `共 ${providers.length} 家服务商 · ${keyedCount} 家已存密钥`
                  : "暂未接入服务商"}
              </span>
            ) : null}
          </div>
          <div className="ai-km-head-actions">
            {!effectiveAddMode && !isReadonly ? (
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={Boolean(busyTag)}
                onClick={() => {
                  setAddMode(true);
                  setErrorMsg("");
                  setStatusMsg("");
                }}
              >
                <Plus size={14} aria-hidden="true" />
                <span>添加服务商</span>
              </button>
            ) : null}
            <button
              ref={closeBtnRef}
              type="button"
              className="ai-inline-icon-btn"
              aria-label="关闭抽屉"
              onClick={onClose}
            >
              <X size={16} aria-hidden="true" />
            </button>
          </div>
        </header>

        <div className="ai-km-body">
          {isReadonly ? (
            <div className="ai-inline-readonly-banner" role="note">
              <ShieldAlert size={14} aria-hidden="true" />
              <span>模型与密钥仅支持在电脑端主窗口修改。</span>
            </div>
          ) : null}

          {storeError && !forbidden ? (
            <p className="ai-inline-note is-warn" role="alert">{storeError}</p>
          ) : null}
          {errorMsg ? (
            <p className="ai-inline-note is-warn" role="alert">{errorMsg}</p>
          ) : null}
          {statusMsg ? (
            <div className="ai-inline-status-bar" role="status">
              <CheckCircle2 size={14} className="ai-inline-ico-ok" aria-hidden="true" />
              <span>{statusMsg}</span>
            </div>
          ) : null}

          {effectiveAddMode ? (
            <VendorConnectFlow
              slotId=""
              catalog={effectiveCatalog}
              snapshot={snapshot}
              providers={providers}
              disabled={isReadonly}
              busy={Boolean(busyTag)}
              showFooterLink={false}
              onCreatedProvider={async (created, createRes, refreshRes, note) => {
                await syncMutation(refreshRes?.ok ? refreshRes : createRes);
                setAddMode(false);
                if (created?.id) {
                  setExpandedModelsProviderId(created.id);
                }
                setStatusMsg(note || "已添加新服务商");
              }}
            />
          ) : (
            <>
              <p className="ai-inline-note">
                在这里统一维护全部密钥与模型能力；改动后语音中心、创作画板和加工反馈立即同步。
              </p>

              {loading && !snapshot ? (
                <div className="ai-inline-loading">
                  <span className="ai-inline-spin" aria-hidden="true" />
                  <span>正在加载服务商列表…</span>
                </div>
              ) : null}

              {!loading && providers.length === 0 ? (
                <div className="ai-inline-empty">
                  <strong>还没有接入任何服务商</strong>
                  <span>
                    {isReadonly
                      ? "请在电脑端主窗口接入服务商。"
                      : "点击右上角「添加服务商」，填一次密钥即可全站共用。"}
                  </span>
                </div>
              ) : null}

              <div className="ai-km-cards">
                {providers.map((provider) => {
                  const vid = resolveProviderVendorId(provider, effectiveCatalog);
                  const protoInfo = aiProtocolInfo(provider.protocol);
                  const presetInfo = provider.gateway_preset ? localGatewayPresetInfo(provider.gateway_preset) : null;
                  const usedSlots = providerUsedSlots(snapshot, provider.id);
                  const inUse = usedSlots.length > 0;
                  const models = Array.isArray(provider.models) ? provider.models : [];
                  const isModelsOpen = expandedModelsProviderId === provider.id;
                  const isFocused = Boolean(focusProviderId && focusProviderId === provider.id);
                  const testRes = testResults[provider.id] || null;
                  const canHttpTest = protocolSupportsHttpTest(provider.protocol);
                  const isStaticPresets = protocolUsesStaticModelPresets(provider.protocol);
                  const needle = isModelsOpen ? modelSearch.trim().toLowerCase() : "";
                  const showCapFilters = isModelsOpen && models.length > 12;
                  const capFilterOptions = showCapFilters
                    ? DRAWER_CAP_FILTERS
                      .map((opt) => ({
                        ...opt,
                        count: opt.id === "all"
                          ? models.length
                          : models.filter((m) => modelMatchesDrawerCapFilter(m, opt.id)).length,
                      }))
                      .filter((opt) => opt.id === "all" || opt.count > 0)
                    : [];
                  const effectiveCapFilter = showCapFilters && capFilterOptions.some((o) => o.id === modelCapFilter)
                    ? modelCapFilter
                    : "all";
                  const capFilteredModels = effectiveCapFilter === "all"
                    ? models
                    : models.filter((m) => modelMatchesDrawerCapFilter(m, effectiveCapFilter));
                  const filteredModels = needle
                    ? capFilteredModels.filter((m) => {
                      if (String(m.id || "").toLowerCase().includes(needle)) return true;
                      if (String(m.display_name || "").toLowerCase().includes(needle)) return true;
                      if (typeof m.family === "string" && m.family.toLowerCase().includes(needle)) return true;
                      const maker = inferModelMaker(m);
                      return maker !== "其他" && maker.toLowerCase().includes(needle);
                    })
                    : capFilteredModels;
                  const useGroupedPills = isModelsOpen && filteredModels.length > 12;
                  const kmMakerGroups = isModelsOpen ? groupModelsByMaker(filteredModels) : [];
                  const activeModelIdsOnProvider = isModelsOpen
                    ? collectProviderActiveModelIds(snapshot, provider.id)
                    : [];
                  const activeModelSummariesOnProvider = activeModelIdsOnProvider.map((mid) => {
                    const obj = models.find((m) => m.id === mid) || null;
                    return { modelId: mid, label: obj ? modelShortDisplayName(obj) : modelShortDisplayName(mid) };
                  });
                  const capFilterUnsupportedNote = isModelsOpen && effectiveCapFilter === "asr"
                    && !isProviderAllowedForSlot("voice_asr", provider, effectiveCatalog)
                    ? "该服务商协议暂不支持 MOSS 的语音识别接口，仅作目录展示。"
                    : isModelsOpen && effectiveCapFilter === "tts"
                      && !isProviderAllowedForSlot("voice_tts", provider, effectiveCatalog)
                      ? "该服务商协议暂不支持 MOSS 的语音合成接口，仅作目录展示。"
                      : "";
                  const editingModelIdOnProvider = editingCapKey.startsWith(`${provider.id}::`)
                    ? editingCapKey.slice(provider.id.length + 2)
                    : "";
                  const needsKey = provider.key_requirement === "required"
                    && !provider.has_key
                    && !protocolIsKeyless(provider.protocol);
                  const statusDotTone = !provider.enabled ? "is-off" : needsKey ? "is-warn" : "is-on";
                  const statusDotTitle = !provider.enabled ? "已停用" : needsKey ? "缺少密钥" : "已启用";

                  return (
                    <article
                      key={provider.id}
                      data-km-provider-id={provider.id}
                      className={`ai-km-card${provider.enabled ? "" : " is-off"}${isFocused ? " is-focused" : ""}`}
                    >
                      <div className="ai-km-card-top">
                        <VendorMark vendorId={vid} size="lg" />
                        <div className="ai-km-card-meta">
                          <div className="ai-km-card-name-row">
                            <span
                              className={`ai-km-status-dot ${statusDotTone}`}
                              title={statusDotTitle}
                              aria-hidden="true"
                            />
                            <strong>{provider.name}</strong>
                            <span className="ai-km-proto-tag">
                              {protoInfo?.shortLabel || provider.protocol}
                              {presetInfo ? ` · ${presetInfo.label}` : ""}
                            </span>
                          </div>
                          <small className="ai-km-card-sub">
                            {inUse
                              ? `正在为 ${usedSlots.length} 项功能服务`
                              : "暂未绑定功能"}
                          </small>
                        </div>
                        {!protocolIsKeyless(provider.protocol) ? (
                          <button
                            type="button"
                            role="switch"
                            aria-checked={Boolean(provider.enabled)}
                            aria-label={`启用 ${provider.name}`}
                            className={`ai-inline-switch${provider.enabled ? " is-on" : ""}`}
                            disabled={isReadonly || Boolean(busyTag)}
                            onClick={() => void handleToggleEnabled(provider)}
                          />
                        ) : null}
                      </div>

                      {inUse ? (
                        <div className="ai-km-slot-pills" aria-label="在用功能">
                          {usedSlots.map((u) => (
                            onJumpToSlot ? (
                              <button
                                key={`${u.slotId}-${u.isFallback ? "fb" : "main"}`}
                                type="button"
                                className="ai-km-slot-pill is-clickable"
                                onClick={() => {
                                  onClose?.();
                                  onJumpToSlot(u.slotId);
                                }}
                              >
                                <span>{u.label}</span>
                                <ChevronRight size={12} aria-hidden="true" />
                              </button>
                            ) : (
                              <span key={`${u.slotId}-${u.isFallback ? "fb" : "main"}`} className="ai-km-slot-pill">
                                {u.label}
                              </span>
                            )
                          ))}
                        </div>
                      ) : null}

                      <InlineKeyReplaceRow
                        provider={provider}
                        usedSlots={usedSlots}
                        currentSlotId=""
                        catalog={effectiveCatalog}
                        disabled={isReadonly}
                        busy={Boolean(busyTag)}
                        flashDone={flashKeyProviderId === provider.id}
                        onReplaceKey={handleReplaceKey}
                        onEnableProvider={handleToggleEnabled}
                        onClearKey={handleClearKey}
                      />

                      <div className="ai-km-card-actions">
                        <button
                          type="button"
                          className={`btn btn-ghost btn-sm ai-km-action-models${isModelsOpen ? " is-open" : ""}`}
                          aria-expanded={isModelsOpen}
                          onClick={() => {
                            setExpandedModelsProviderId(isModelsOpen ? "" : provider.id);
                            setModelSearch("");
                            setModelCapFilter("all");
                            setEditingCapKey("");
                          }}
                        >
                          <span>{isModelsOpen ? "收起模型" : `查看模型 / 改能力 (${models.length})`}</span>
                        </button>

                        {!isReadonly ? (
                          <button
                            type="button"
                            className="btn btn-ghost btn-sm ai-km-action-util"
                            disabled={Boolean(busyTag)}
                            title={isStaticPresets ? "读取内置预设模型，不发网络请求" : "仅发 1 次免费只读请求获取模型列表"}
                            onClick={() => void handleRefreshModels(provider)}
                          >
                            {busyTag === `refresh-${provider.id}`
                              ? <span className="ai-inline-spin" aria-hidden="true" />
                              : <RefreshCw size={13} aria-hidden="true" />}
                            <span>{isStaticPresets ? "载入预设" : "刷新列表"}</span>
                          </button>
                        ) : null}

                        {!isReadonly && canHttpTest ? (
                          <button
                            type="button"
                            className="btn btn-ghost btn-sm ai-km-action-util"
                            disabled={testingProviderId === provider.id
                              ? false
                              : (Boolean(busyTag) || !provider.enabled)}
                            title={testingProviderId === provider.id
                              ? "停止这次检查"
                              : "仅发 1 次免费只读请求检查账号与密钥，不测试具体模型"}
                            onClick={() => void handleTestProvider(provider)}
                          >
                            {testingProviderId === provider.id
                              ? <span className="ai-inline-spin" aria-hidden="true" />
                              : <Wifi size={13} aria-hidden="true" />}
                            <span>{testingProviderId === provider.id ? "停止检查" : "检查账号"}</span>
                          </button>
                        ) : null}

                        {!isReadonly && !canHttpTest ? (
                          <span className="ai-km-no-probe-hint" data-km-no-probe="true">
                            无免费账号检查，请在语音中心测试模型
                          </span>
                        ) : null}

                        <span className="ai-inline-keybar-grow" />

                        {!isReadonly ? (
                          <button
                            type="button"
                            className="btn btn-danger-ghost btn-sm ai-km-action-delete"
                            disabled={Boolean(busyTag) || inUse}
                            title={inUse ? "仍有功能正在使用，请先切换掉再删除" : `删除 ${provider.name}`}
                            onClick={() => void handleDeleteProvider(provider)}
                          >
                            <Trash2 size={13} aria-hidden="true" />
                            <span>删除</span>
                          </button>
                        ) : null}
                      </div>

                      {inUse && !isReadonly ? (
                        <p className="ai-km-inuse-hint">仍在被上述功能使用，先换掉才能删除。</p>
                      ) : null}

                      {testRes ? (
                        <p className={`ai-inline-note${testRes.ok ? " is-ok" : " is-warn"}`} role="status">
                          {testRes.text}
                        </p>
                      ) : null}

                      {isModelsOpen ? (
                        <div className="ai-km-models-pane">
                          <div className="ai-km-models-toolbar">
                            <div className="ai-inline-search-wrap">
                              <Search size={13} className="ai-inline-search-ico" aria-hidden="true" />
                              <input
                                type="text"
                                className="text-input ai-inline-search-input"
                                value={modelSearch}
                                placeholder={`筛选模型（共 ${models.length} 个）`}
                                onChange={(e) => setModelSearch(e.target.value)}
                              />
                              {modelSearch ? (
                                <button
                                  type="button"
                                  className="ai-inline-icon-btn"
                                  aria-label="清空模型搜索"
                                  onClick={() => setModelSearch("")}
                                >
                                  <X size={13} aria-hidden="true" />
                                </button>
                              ) : null}
                            </div>
                          </div>

                          {showCapFilters ? (
                            <div
                              className="ai-km-cap-filters"
                              role="radiogroup"
                              aria-label="按能力筛选模型"
                              data-km-cap-filters={provider.id}
                            >
                              {capFilterOptions.map((opt) => {
                                const selected = effectiveCapFilter === opt.id;
                                return (
                                  <button
                                    key={opt.id}
                                    type="button"
                                    role="radio"
                                    aria-checked={selected}
                                    data-km-cap-filter={opt.id}
                                    className={`ai-km-cap-filter-pill${selected ? " is-on" : ""}`}
                                    onClick={() => setModelCapFilter(opt.id)}
                                  >
                                    <span>{opt.label}</span>
                                    <span className="ai-km-cap-filter-count">{opt.count}</span>
                                  </button>
                                );
                              })}
                            </div>
                          ) : null}

                          {capFilterUnsupportedNote ? (
                            <p
                              className="ai-km-cap-unsupported"
                              role="note"
                              data-km-cap-unsupported={effectiveCapFilter === "asr" ? "voice_asr" : "voice_tts"}
                            >
                              <Info size={13} aria-hidden="true" />
                              <span>{capFilterUnsupportedNote}</span>
                            </p>
                          ) : null}

                          {!isReadonly ? (
                            <div className="ai-inline-manual-row">
                              <input
                                type="text"
                                className="text-input mono"
                                placeholder="手动添加模型 ID…"
                                value={manualModelInputs[provider.id] || ""}
                                disabled={Boolean(busyTag)}
                                onChange={(e) => setManualModelInputs((prev) => ({
                                  ...prev,
                                  [provider.id]: e.target.value,
                                }))}
                                onKeyDown={(e) => {
                                  if (e.key === "Enter" && String(manualModelInputs[provider.id] || "").trim()) {
                                    e.preventDefault();
                                    void handleAddManualModel(provider);
                                  }
                                }}
                              />
                              <button
                                type="button"
                                className="btn btn-ghost btn-sm"
                                disabled={Boolean(busyTag) || !String(manualModelInputs[provider.id] || "").trim()}
                                onClick={() => void handleAddManualModel(provider)}
                              >
                                添加
                              </button>
                            </div>
                          ) : null}

                          {filteredModels.length === 0 ? (
                            <p className="ai-inline-note">
                              {models.length === 0 ? "暂无已收录模型，可点「刷新」或上方手填添加。" : "没有匹配的模型。"}
                            </p>
                          ) : (
                            <div className={`ai-inline-model-list ai-km-model-list${useGroupedPills ? " is-pill-grid" : ""}`}>
                              <ModelMakerGroups
                                providerId={provider.id}
                                groups={kmMakerGroups}
                                totalCount={filteredModels.length}
                                useCompactPills={useGroupedPills}
                                hasSearchQuery={Boolean(needle)}
                                anchorModelIds={activeModelIdsOnProvider}
                                groupActiveSummaries={activeModelSummariesOnProvider}
                                groupDataAttr="data-km-maker-group"
                                editingModelId={isReadonly ? "" : editingModelIdOnProvider}
                                manualByProvider={makerManualByProvider}
                                onManualByProviderChange={setMakerManualByProvider}
                                renderModel={(model, group) => {
                                  const capKey = `${provider.id}::${model.id}`;
                                  const capOpen = editingCapKey === capKey;
                                  const ctxLabel = formatContextWindow(model.context_window);
                                  const isInUseModel = activeModelIdsOnProvider.includes(model.id);

                                  if (useGroupedPills) {
                                    const shortName = modelShortDisplayName(model);
                                    const isDuplicate = group.duplicateNames.has(shortName.toLowerCase());
                                    const capTags = compactModelCapTags(model, { inDrawer: true });
                                    const fullTitle = modelFullCapSummary(model);
                                    return (
                                      <div
                                        key={model.id}
                                        className={`ai-inline-mpill${isInUseModel ? " is-active" : ""}${capOpen ? " is-editing" : ""}`}
                                        data-km-model-id={model.id}
                                        data-compact-pill="true"
                                      >
                                        <button
                                          type="button"
                                          className="ai-inline-mpill-pick"
                                          title={fullTitle}
                                          aria-label={fullTitle}
                                          disabled={isReadonly || Boolean(busyTag)}
                                          aria-expanded={capOpen}
                                          onClick={() => setEditingCapKey(capOpen ? "" : capKey)}
                                        >
                                          <span className="ai-inline-mpill-name">{shortName}</span>
                                          {capTags.length > 0 ? (
                                            <span className="ai-inline-mpill-caps" data-compact-caps={capTags.join(",")}>
                                              {capTags.join(" · ")}
                                            </span>
                                          ) : null}
                                          {isDuplicate && model.id !== shortName ? (
                                            <span className="ai-inline-mpill-disambig mono" data-disambig-id={model.id}>
                                              {model.id}
                                            </span>
                                          ) : null}
                                          {ctxLabel ? (
                                            <span className="ai-inline-mpill-ctx mono">{ctxLabel}</span>
                                          ) : null}
                                        </button>
                                        {!isReadonly ? (
                                          <>
                                            <button
                                              type="button"
                                              className={`ai-inline-mpill-cap-btn${capOpen ? " is-open" : ""}`}
                                              aria-expanded={capOpen}
                                              aria-label={`修改 ${model.id} 能力`}
                                              title={capOpen ? "收起能力编辑" : "改能力"}
                                              disabled={Boolean(busyTag)}
                                              onClick={() => setEditingCapKey(capOpen ? "" : capKey)}
                                            >
                                              <SlidersHorizontal size={11} aria-hidden="true" />
                                            </button>
                                            <button
                                              type="button"
                                              className="ai-inline-mpill-cap-btn is-danger"
                                              aria-label={`移除 ${model.id}`}
                                              title={`移除 ${model.id}`}
                                              disabled={Boolean(busyTag)}
                                              onClick={() => void handleDeleteModel(provider, model)}
                                            >
                                              <Trash2 size={11} aria-hidden="true" />
                                            </button>
                                          </>
                                        ) : null}
                                      </div>
                                    );
                                  }

                                  const effCaps = effectiveModelCapabilities(model);
                                  const brokenSlots = capOpen ? findBrokenSlotsForModel(snapshot, provider.id, model) : [];
                                  return (
                                    <div
                                      key={model.id}
                                      className={`ai-inline-model-row${isInUseModel ? " is-active" : ""}${capOpen ? " is-editing" : ""}`}
                                      data-km-model-id={model.id}
                                    >
                                      <div className="ai-inline-model-main ai-km-model-row-main">
                                        <div className="ai-km-model-info">
                                          <span className="ai-inline-model-id mono">{model.id}</span>
                                          <span className="ai-inline-cap-badges">
                                            {ctxLabel ? <span className="ai-inline-cap-pill mono">{ctxLabel}</span> : null}
                                            {effCaps.length > 0 ? (
                                              effCaps.map((c) => (
                                                <span key={c} className="ai-inline-cap-pill">
                                                  {AI_CAPABILITY_LABELS[c] || c}
                                                </span>
                                              ))
                                            ) : isJevModelId(model.id) ? (
                                              <span className="ai-inline-cap-pill is-hit">Jev 决策</span>
                                            ) : (
                                              <span className="ai-inline-cap-pill">未标注</span>
                                            )}
                                          </span>
                                        </div>
                                        {!isReadonly ? (
                                          <div className="ai-km-model-btns">
                                            <button
                                              type="button"
                                              className={`ai-inline-gear-btn${capOpen ? " is-open" : ""}`}
                                              aria-expanded={capOpen}
                                              disabled={Boolean(busyTag)}
                                              onClick={() => setEditingCapKey(capOpen ? "" : capKey)}
                                            >
                                              <SlidersHorizontal size={12} aria-hidden="true" />
                                              <span>{capOpen ? "完成" : "改能力"}</span>
                                            </button>
                                            <button
                                              type="button"
                                              className="ai-inline-icon-btn is-danger"
                                              aria-label={`移除 ${model.id}`}
                                              disabled={Boolean(busyTag)}
                                              onClick={() => void handleDeleteModel(provider, model)}
                                            >
                                              <Trash2 size={13} aria-hidden="true" />
                                            </button>
                                          </div>
                                        ) : null}
                                      </div>
                                      {capOpen ? (
                                        <ModelCapabilityEditor
                                          model={model}
                                          affectedBrokenSlots={brokenSlots}
                                          disabled={isReadonly}
                                          busy={Boolean(busyTag)}
                                          onToggleCap={(cap) => {
                                            const nextSet = new Set(effectiveModelCapabilities(model));
                                            if (nextSet.has(cap)) nextSet.delete(cap);
                                            else nextSet.add(cap);
                                            const nextOverrides = AI_CAPABILITY_KEYS.filter((k) => nextSet.has(k));
                                            void handleUpdateModelCaps(provider, model, nextOverrides);
                                          }}
                                          onResetOverrides={() => void handleUpdateModelCaps(provider, model, null)}
                                        />
                                      ) : null}
                                    </div>
                                  );
                                }}
                                renderGroupCapEditor={(editingModel) => {
                                  const brokenSlots = findBrokenSlotsForModel(snapshot, provider.id, editingModel);
                                  return (
                                    <div
                                      className="ai-inline-maker-cap-panel"
                                      data-editing-model-id={editingModel.id}
                                    >
                                      <div className="ai-inline-maker-cap-head">
                                        <span className="mono">{editingModel.id}</span>
                                        <button
                                          type="button"
                                          className="ai-inline-link-subtle"
                                          onClick={() => setEditingCapKey("")}
                                        >
                                          完成
                                        </button>
                                      </div>
                                      <ModelCapabilityEditor
                                        model={editingModel}
                                        affectedBrokenSlots={brokenSlots}
                                        disabled={isReadonly}
                                        busy={Boolean(busyTag)}
                                        onToggleCap={(cap) => {
                                          const nextSet = new Set(effectiveModelCapabilities(editingModel));
                                          if (nextSet.has(cap)) nextSet.delete(cap);
                                          else nextSet.add(cap);
                                          const nextOverrides = AI_CAPABILITY_KEYS.filter((k) => nextSet.has(k));
                                          void handleUpdateModelCaps(provider, editingModel, nextOverrides);
                                        }}
                                        onResetOverrides={() => void handleUpdateModelCaps(provider, editingModel, null)}
                                      />
                                    </div>
                                  );
                                }}
                              />
                            </div>
                          )}
                        </div>
                      ) : null}
                    </article>
                  );
                })}
              </div>
            </>
          )}
        </div>

        {!effectiveAddMode ? (
          <footer className="ai-km-foot">
            <section
              id="ai-km-model-catalog"
              className="ai-km-catalog-bar"
              aria-label="模型能力目录"
            >
              <div className="ai-km-catalog-head">
                <div className="ai-km-catalog-meta-wrap">
                  <Layers size={13} className="ai-inline-ico-muted" aria-hidden="true" />
                  <span
                    className="ai-km-catalog-meta"
                    data-testid="ai-km-catalog-meta"
                    title={catalogSummaryText}
                  >
                    {catalogSummaryText}
                  </span>
                  {effectiveCatalogStatus ? (
                    <span
                      className={`ai-km-catalog-badge${effectiveCatalogStatus.is_synced ? " is-synced" : ""}`}
                      data-testid="ai-km-catalog-badge"
                    >
                      {effectiveCatalogStatus.is_synced ? "已在线同步" : "内置快照"}
                    </span>
                  ) : null}
                </div>
                {lastCheckedLabel ? (
                  <span className="ai-km-catalog-checked" data-testid="ai-km-catalog-checked">
                    上次检查 {lastCheckedLabel}
                  </span>
                ) : null}
              </div>

              <div className="ai-km-catalog-controls">
                <label
                  className={`ai-km-catalog-toggle${catalogControlsDisabled ? " is-disabled" : ""}`}
                  htmlFor="ai-km-catalog-auto-sync"
                >
                  <input
                    id="ai-km-catalog-auto-sync"
                    type="checkbox"
                    role="switch"
                    className="ai-km-catalog-switch"
                    checked={autoSyncEnabled}
                    disabled={catalogControlsDisabled}
                    onChange={(e) => void handleToggleCatalogAutoSync(e.target.checked)}
                  />
                  <span>自动更新（每 24 小时）</span>
                </label>

                <button
                  id="ai-km-catalog-sync-btn"
                  type="button"
                  className="btn btn-ghost btn-sm"
                  disabled={catalogControlsDisabled}
                  onClick={() => void handleSyncCatalogNow()}
                >
                  {isCatalogSyncing
                    ? <span className="ai-inline-spin" aria-hidden="true" />
                    : <RefreshCw size={13} aria-hidden="true" />}
                  <span>{isCatalogSyncing ? "更新中…" : "立即更新"}</span>
                </button>
              </div>

              <div className="ai-km-catalog-foot-row">
                <p className="ai-km-catalog-note">
                  仅匿名拉取公开目录，不发密钥或模型名
                </p>
                {!isReadonly ? (
                  <button
                    type="button"
                    className="btn btn-danger-ghost btn-sm ai-km-cleanup-btn"
                    disabled={Boolean(busyTag) || snapshot?.lifecycle !== "registry_active"}
                    title="删除历史版本残留的独立旧密钥，不影响当前已存服务商密钥"
                    onClick={() => void handleCleanupLegacy()}
                  >
                    <AlertTriangle size={12} aria-hidden="true" />
                    <span>清理旧密钥</span>
                  </button>
                ) : null}
              </div>

              {catalogFeedback ? (
                <p
                  className={`ai-km-catalog-feedback${catalogFeedback.tone === "warn" ? " is-warn" : " is-ok"}`}
                  data-testid="ai-km-catalog-feedback"
                  role={catalogFeedback.tone === "warn" ? "alert" : "status"}
                >
                  {catalogFeedback.text}
                </p>
              ) : null}
            </section>
          </footer>
        ) : null}
      </aside>
    </div>
  );
}

/**
 * 全局「模型与密钥」总管抽屉（外层判断可见性，内层挂载 Hooks，遵守 standards.md）。
 * 支持受控（传 `open`/`onClose`）与非受控（由 `openKeyManagerDrawer()` 全局触发）两种用法。
 */
export function KeyManagerDrawer({
  open,
  onClose,
  disabled = false,
  focusProviderId,
  openAdd,
  onJumpToSlot,
  onChanged,
}) {
  const drawerState = useKeyManagerDrawerState();
  const isOpen = typeof open === "boolean" ? open : drawerState.open;
  if (!isOpen) return null;

  const effectiveFocusId = focusProviderId !== undefined ? focusProviderId : drawerState.focusProviderId;
  const effectiveOpenAdd = openAdd !== undefined ? openAdd : drawerState.openAdd;
  const handleClose = () => {
    closeKeyManagerDrawer();
    onClose?.();
  };

  const body = (
    <KeyManagerDrawerBody
      key={`${drawerState.nonce}-${effectiveOpenAdd ? "add" : "list"}-${effectiveFocusId}`}
      disabled={disabled}
      focusProviderId={effectiveFocusId}
      openAdd={effectiveOpenAdd}
      onClose={handleClose}
      onJumpToSlot={onJumpToSlot}
      onChanged={onChanged}
    />
  );

  if (typeof document !== "undefined" && document.body) {
    return createPortal(body, document.body);
  }
  return body;
}
