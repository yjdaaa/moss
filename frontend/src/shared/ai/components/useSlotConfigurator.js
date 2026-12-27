// InlineSlotConfigurator 核心状态与变更编排钩子（两层切换、同步锁、绑定保存与来源切换、键盘快捷键）。
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { boundSlotState, slotChoiceProblem } from "../slotSourceState.js";
import {
  AI_SLOT_DEFS,
  aiProviderErrorMessage,
  bindingScopeStale,
  buildSlotBindingPlan,
  filterLatestPerFamily,
  groupModelsByMaker,
  inferModelMaker,
  isProviderAllowedForSlot,
  isRegistryConflict,
  modelShortDisplayName,
  partitionSlotModels,
  protocolIsKeyless,
  providerUsedSlots,
  selectProviderById,
  setAiSlotBinding,
  slotDisplayName,
  slotModelMatch,
  slotRequiredCapability,
  upsertAiProviderModel,
} from "../aiProviders.js";
import { FALLBACK_AI_CATALOG } from "../aiCatalog.js";
import { useAiRegistry } from "../aiRegistryStore.js";
import { readSlotModel, rememberSlotModel } from "../slotModelMemory.js";
import {
  EMPTY_DRAFT,
  capabilityActionLabel,
  isElementVisible,
  isOnTopmostSurface,
} from "./slotConfigHelpers.js";
import { useSlotModelTest } from "./useSlotModelTest.js";
import { createSlotProviderMutations } from "./useSlotProviderMutations.js";

export function useSlotConfigurator({
  slotId,
  disabled,
  onChanged,
  onVoiceSync,
  showTestButton,
  forEdit,
  onDraftChange,
  localSources,
  runtimeOverride,
  onSwitchToCloud,
  idleReason,
  runtimeBinding,
  runtimeSync,
  switchEpoch,
  externalBusy,
  onBusyChange,
  initialView,
}) {
  const {
    snapshot, catalog, loading, error: storeError, forbidden,
    voiceSync, voiceSyncTimedOut, refresh, applyMutationResult, retryVoiceSyncPoll,
  } = useAiRegistry({ enabled: !disabled });

  const [view, setView] = useState(initialView);
  const [switchResult, setSwitchResult] = useState(null);
  const [makerManualByProvider, setMakerManualByProvider] = useState({});
  const [pendingSelection, setPendingSelection] = useState(null);
  const [revealAnchorNonce, setRevealAnchorNonce] = useState(0);
  const [modelQuery, setModelQuery] = useState("");
  const [showAllFamilies, setShowAllFamilies] = useState(false);
  const [unknownOpen, setUnknownOpen] = useState(false);
  const [hiddenOpen, setHiddenOpen] = useState(false);
  const [editingCapModelId, setEditingCapModelId] = useState("");
  const [busyTag, setBusyTag] = useState("");
  const [statusMsg, setStatusMsg] = useState("");
  const [errorMsg, setErrorMsg] = useState("");
  const [flashKeyProviderId, setFlashKeyProviderId] = useState("");
  const [lastUndoBinding, setLastUndoBinding] = useState(null);

  const [ttsVoiceDraft, setTtsVoiceDraft] = useState("");
  const [ttsSpeedDraft, setTtsSpeedDraft] = useState("");
  const [ttsPromptDraft, setTtsPromptDraft] = useState("");
  const [ttsExtrasDirty, setTtsExtrasDirty] = useState(false);
  const [editModelInput, setEditModelInput] = useState("");

  const rootRef = useRef(null);
  const anchorBarRef = useRef(null);
  const flashTimerRef = useRef(null);
  const actionLockRef = useRef(false);
  const cloudSwitchRef = useRef(null);
  const onDraftChangeRef = useRef(onDraftChange);
  const prevDraftKeyRef = useRef("false||||");

  useEffect(() => { onDraftChangeRef.current = onDraftChange; }, [onDraftChange]);
  useEffect(() => () => {
    if (flashTimerRef.current) clearTimeout(flashTimerRef.current);
    if (prevDraftKeyRef.current !== "false||||") {
      prevDraftKeyRef.current = "false||||";
      onDraftChangeRef.current?.(EMPTY_DRAFT);
    }
  }, []);

  const isReadonly = Boolean(disabled || forbidden);
  const isRuntimeOverride = Boolean(runtimeOverride?.active);
  const effectiveCatalog = catalog || FALLBACK_AI_CATALOG;
  const providers = useMemo(() => (Array.isArray(snapshot?.providers) ? snapshot.providers : []), [snapshot?.providers]);
  const revision = Number.isSafeInteger(snapshot?.registry_revision) ? snapshot.registry_revision : 0;
  const slotDef = useMemo(() => AI_SLOT_DEFS.find((d) => d.id === slotId) || null, [slotId]);
  const currentBinding = useMemo(() => snapshot?.slots?.[slotId] || { mode: "unbound" }, [snapshot?.slots, slotId]);
  const isBound = currentBinding?.mode === "registry_ref" && Boolean(currentBinding.provider_id);
  const boundProvider = isBound ? selectProviderById(providers, currentBinding.provider_id) : null;
  const canSwitchToCloud = Boolean(isRuntimeOverride && runtimeOverride.canSwitchToCloud);
  const cloudLocked = isRuntimeOverride && !canSwitchToCloud;
  const controlsBusy = Boolean(busyTag || externalBusy);
  const scopeStale = bindingScopeStale(currentBinding, boundProvider);
  const slotSync = runtimeSync && !(voiceSync?.saved_registry_revision > runtimeSync.saved_registry_revision)
    ? runtimeSync
    : voiceSync;
  const boundState = boundSlotState({
    slotId, binding: currentBinding, provider: boundProvider, overridden: isRuntimeOverride,
    idle: Boolean(idleReason), runtime: runtimeBinding, sync: slotId.startsWith("voice_") ? slotSync : null,
  });
  const boundLive = boundState.selected && !boundState.problem;
  useEffect(() => { cloudSwitchRef.current = { canSwitchToCloud, onSwitchToCloud }; });
  const effectiveForEdit = Boolean(forEdit && slotId === "draw_image");
  const requiredCap = slotRequiredCapability(slotId, { forEdit: effectiveForEdit });
  const requiredCapLabel = capabilityActionLabel(requiredCap);

  const slotProviders = useMemo(
    () => providers.filter((p) => Boolean(p && isProviderAllowedForSlot(slotId, p, effectiveCatalog))),
    [providers, slotId, effectiveCatalog],
  );
  const lastModels = useMemo(
    () => new Map(slotProviders.map((p) => [
      p.id,
      isBound && currentBinding.provider_id === p.id ? currentBinding : readSlotModel(slotId, p.id),
    ])),
    [slotProviders, slotId, isBound, currentBinding],
  );
  const unsupportedSavedProviders = useMemo(() => {
    if (effectiveForEdit) return [];
    return providers.filter((p) => {
      if (!p || !p.enabled) return false;
      const hasCredentialOrKeyless = Boolean(p.has_key || p.key_requirement === "optional" || protocolIsKeyless(p.protocol));
      return hasCredentialOrKeyless && !isProviderAllowedForSlot(slotId, p, effectiveCatalog);
    });
  }, [effectiveForEdit, providers, slotId, effectiveCatalog]);

  const pendingProvider = useMemo(
    () => (pendingSelection ? selectProviderById(providers, pendingSelection.providerId) : null),
    [pendingSelection, providers],
  );
  const pendingPlan = useMemo(() => {
    if (!pendingSelection || !pendingProvider) return null;
    return buildSlotBindingPlan({
      slotId, provider: pendingProvider, modelId: pendingSelection.modelId,
      currentBinding, providers, catalog: effectiveCatalog, forEdit: Boolean(pendingSelection.forEdit),
    });
  }, [pendingSelection, pendingProvider, slotId, currentBinding, providers, effectiveCatalog]);

  const testState = useSlotModelTest({
    slotId, effectiveForEdit, isReadonly, showTestButton, isBound, boundProvider, currentBinding,
    pendingSelection, pendingProvider, pendingPlan, ttsVoiceDraft, ttsSpeedDraft, ttsPromptDraft,
  });
  const { resetTestState } = testState;

  useEffect(() => {
    setModelQuery("");
    setShowAllFamilies(false);
    setUnknownOpen(false);
    setHiddenOpen(false);
    setEditingCapModelId("");
    setStatusMsg("");
    setErrorMsg("");
    resetTestState();
    setLastUndoBinding(null);
    setView(initialView);
    setSwitchResult(null);
    setRevealAnchorNonce(0);
    setPendingSelection(null);
  }, [slotId, effectiveForEdit, initialView, resetTestState]);

  useEffect(() => { if (isBound) rememberSlotModel(slotId, currentBinding); }, [slotId, isBound, currentBinding]);
  useEffect(() => {
    if (slotId !== "voice_tts" || ttsExtrasDirty) return;
    setTtsVoiceDraft(currentBinding?.extras?.voice || "");
    setTtsSpeedDraft(currentBinding?.extras?.speed != null ? String(currentBinding.extras.speed) : "");
    setTtsPromptDraft(currentBinding?.extras?.prompt_text || "");
  }, [slotId, ttsExtrasDirty, currentBinding?.extras?.voice, currentBinding?.extras?.speed, currentBinding?.extras?.prompt_text]);
  useEffect(() => {
    if (slotId === "draw_image") setEditModelInput(currentBinding?.extras?.edit_model_id || "");
  }, [slotId, currentBinding?.extras?.edit_model_id]);

  const activeProvider = effectiveForEdit
    ? boundProvider
    : (view.kind === "provider" ? selectProviderById(slotProviders, view.id) : null);
  const openLocalSource = view.kind === "local" ? localSources.find((s) => s.id === view.id) : null;
  const hasSources = slotProviders.length + localSources.length > 0;
  const screen = effectiveForEdit || activeProvider
    ? "provider"
    : openLocalSource ? "local" : !isReadonly && !loading && (view.kind === "add" || !hasSources) ? "add" : "list";

  const prevViewRef = useRef(view);
  useEffect(() => {
    const prev = prevViewRef.current;
    if (prev === view) return;
    prevViewRef.current = view;
    const key = prev.kind === "local" ? `local:${prev.id}` : prev.id;
    const selector = view.kind === "list" ? `[data-open-source="${key}"]` : "[data-source-back]";
    rootRef.current?.querySelector(selector)?.focus();
  }, [view]);

  useEffect(() => {
    if (!pendingSelection || !snapshot || selectProviderById(providers, pendingSelection.providerId)) return;
    setPendingSelection(null);
    setErrorMsg("所选待确认模型对应的服务商已被移除，已自动取消该未确认选择。");
  }, [pendingSelection, snapshot, providers]);

  const pendingProblem = pendingSelection
    ? slotChoiceProblem({ slotId, provider: pendingProvider, modelId: pendingSelection.modelId, forEdit: Boolean(pendingSelection.forEdit) })
      || pendingPlan?.error || ""
    : "";
  const rescopePlan = useMemo(
    () => (scopeStale
      ? buildSlotBindingPlan({ slotId, provider: boundProvider, modelId: currentBinding.model_id, currentBinding, providers, catalog: effectiveCatalog })
      : null),
    [scopeStale, slotId, boundProvider, currentBinding, providers, effectiveCatalog],
  );

  const draftPayload = useMemo(() => {
    if (!pendingSelection || !pendingProvider) return EMPTY_DRAFT;
    const isFollowGen = Boolean(pendingSelection.forEdit && !pendingSelection.modelId);
    return {
      dirty: true,
      providerId: pendingProvider.id,
      providerName: pendingProvider.name,
      modelId: pendingSelection.modelId,
      label: isFollowGen ? "跟生图用同一个模型" : `${pendingProvider.name} · ${pendingSelection.modelId}`,
    };
  }, [pendingSelection, pendingProvider]);

  useEffect(() => {
    const key = `${draftPayload.dirty}|${draftPayload.providerId}|${draftPayload.providerName}|${draftPayload.modelId}|${draftPayload.label}`;
    if (key === prevDraftKeyRef.current) return;
    prevDraftKeyRef.current = key;
    onDraftChangeRef.current?.(draftPayload);
  }, [draftPayload]);

  useEffect(() => {
    if (!pendingSelection) return;
    const rootEl = rootRef.current;
    const activeEl = document.activeElement;
    if (!rootEl || rootEl.contains(activeEl)) return;
    if (activeEl?.matches("input, textarea, select") || activeEl?.isContentEditable) return;
    if (!isElementVisible(rootEl) || !isOnTopmostSurface(rootEl)) return;
    rootEl.focus({ preventScroll: true });
  }, [pendingSelection]);

  const activeUsedSlots = useMemo(() => (activeProvider ? providerUsedSlots(snapshot, activeProvider.id) : []), [snapshot, activeProvider]);
  const partition = useMemo(() => partitionSlotModels(slotId, activeProvider, { forEdit: effectiveForEdit, query: modelQuery }), [slotId, activeProvider, effectiveForEdit, modelQuery]);
  const activeBoundModelId = useMemo(() => {
    if (!isBound || !activeProvider || currentBinding.provider_id !== activeProvider.id) return "";
    return effectiveForEdit ? (currentBinding.extras?.edit_model_id || "") : (currentBinding.model_id || "");
  }, [isBound, activeProvider, currentBinding, effectiveForEdit]);
  const pendingModelIdOnActiveProvider = useMemo(() => {
    if (!pendingSelection || !activeProvider) return "";
    if (pendingSelection.providerId !== activeProvider.id || Boolean(pendingSelection.forEdit) !== effectiveForEdit) return "";
    return pendingSelection.modelId || "";
  }, [pendingSelection, activeProvider, effectiveForEdit]);

  useEffect(() => {
    if (revealAnchorNonce <= 0 || typeof window === "undefined") return undefined;
    const targetId = pendingModelIdOnActiveProvider || activeBoundModelId;
    if (!targetId) return undefined;
    let raf2 = 0;
    const raf1 = window.requestAnimationFrame(() => {
      raf2 = window.requestAnimationFrame(() => {
        for (const el of rootRef.current?.querySelectorAll("[data-model-id]") || []) {
          if (el.getAttribute("data-model-id") === targetId) {
            el.scrollIntoView?.({ behavior: "smooth", block: "nearest" });
            break;
          }
        }
      });
    });
    return () => { window.cancelAnimationFrame(raf1); if (raf2) window.cancelAnimationFrame(raf2); };
  }, [revealAnchorNonce, pendingModelIdOnActiveProvider, activeBoundModelId]);

  const pinnedMismatchBoundModel = useMemo(() => {
    if (!activeBoundModelId || !activeProvider || partition.matched.some((m) => m.id === activeBoundModelId)) return null;
    const fromFull = partitionSlotModels(slotId, activeProvider, { forEdit: effectiveForEdit });
    const found = [...fromFull.matched, ...fromFull.unknown, ...fromFull.hidden].find((m) => m.id === activeBoundModelId);
    const modelObj = found || { id: activeBoundModelId, display_name: null, detected_capabilities: [], capability_overrides: null, provenance: "unknown" };
    const verdict = slotModelMatch(slotId, modelObj, { forEdit: effectiveForEdit });
    return verdict === "match" && !modelQuery.trim() ? null : { model: modelObj, verdict };
  }, [activeBoundModelId, activeProvider, partition.matched, slotId, effectiveForEdit, modelQuery]);

  const notifyAfterMutation = useCallback(async (res, slot = "") => {
    const updatedSnap = await applyMutationResult(res, { sync: true, slot });
    const vs = res?.data?.result?.voice_sync ?? updatedSnap?.voice_sync ?? null;
    onChanged?.();
    if (vs) onVoiceSync?.(vs);
  }, [applyMutationResult, onChanged, onVoiceSync]);

  const handleMutationError = useCallback(async (res, prefix) => {
    if (isRegistryConflict(res)) {
      await refresh({ silent: true });
      setErrorMsg("配置已在其他位置更新，已自动刷新最新状态，请再操作一次。");
      return;
    }
    setErrorMsg(`${prefix}：${aiProviderErrorMessage(res)}`);
  }, [refresh]);

  const runAction = async (tag, fn) => {
    if (actionLockRef.current) return undefined;
    actionLockRef.current = true;
    setBusyTag(tag);
    onBusyChange?.(true);
    setErrorMsg("");
    try {
      return await fn();
    } finally {
      actionLockRef.current = false;
      setBusyTag("");
      onBusyChange?.(false);
    }
  };

  const putSlotBinding = async (nextBinding, successText, { recordUndo = true } = {}) => {
    const prevBinding = currentBinding?.mode === "registry_ref" ? JSON.parse(JSON.stringify(currentBinding)) : { mode: "unbound" };
    const res = await setAiSlotBinding(slotId, nextBinding, revision);
    if (!res.ok || !res.data?.success) {
      await handleMutationError(res, `切换「${slotDisplayName(slotId)}」模型失败`);
      return null;
    }
    await notifyAfterMutation(res, slotId);
    setLastUndoBinding(recordUndo ? prevBinding : null);
    setStatusMsg(successText);
    return res.data.result.registry_revision;
  };
  const commitSlotBinding = async (nextBinding, successText, options) => (
    isReadonly ? false : runAction(`bind-${slotId}`, () => putSlotBinding(nextBinding, successText, options))
  );

  const mutations = createSlotProviderMutations({
    slotId, isReadonly, snapshot, providers, revision, activeUsedSlots, isBound, boundProvider, currentBinding,
    scopeStale, requiredCap, requiredCapLabel, lastUndoBinding, ttsVoiceDraft, ttsSpeedDraft, ttsPromptDraft,
    setTtsExtrasDirty, setView, setPendingSelection, setLastUndoBinding, setTestResult: testState.setTestResult,
    setSwitchResult, setStatusMsg, setErrorMsg, setFlashKeyProviderId, flashTimerRef,
    refresh, notifyAfterMutation, handleMutationError, runAction, commitSlotBinding,
  });

  const handleStageModel = (provider, rawModelId) => {
    if (isReadonly || !provider) return;
    const modelId = String(rawModelId || "").trim();
    setErrorMsg("");
    setSwitchResult(null);
    if (effectiveForEdit) {
      if (!isBound || !boundProvider) return;
      const currentEditId = currentBinding.extras?.edit_model_id || "";
      const normalizedTarget = modelId === currentBinding.model_id ? "" : modelId;
      setPendingSelection(normalizedTarget === currentEditId ? null : { providerId: boundProvider.id, modelId: normalizedTarget, forEdit: true });
      return;
    }
    if (!modelId) { setErrorMsg("请先填写模型 ID"); return; }
    if (isBound && currentBinding.provider_id === provider.id && currentBinding.model_id === modelId) {
      setPendingSelection(null);
      return;
    }
    const plan = buildSlotBindingPlan({ slotId, provider, modelId, currentBinding, providers, catalog: effectiveCatalog, forEdit: false });
    if (plan.error) { setErrorMsg(plan.error); return; }
    setPendingSelection({ providerId: provider.id, modelId, forEdit: false });
  };

  const switchToCloud = async ({ target, name, justSaved }) => {
    setBusyTag(`switch-${slotId}`);
    setStatusMsg("");
    setLastUndoBinding(null);
    setSwitchResult(null);
    const result = await cloudSwitchRef.current.onSwitchToCloud(target);
    if (result.ok) {
      setSwitchResult({ ok: true, text: `已换成 ${name} · ${result.text}` });
    } else if (result.changed) {
      setSwitchResult({ ok: false, text: result.text });
      await refresh({ silent: true });
    } else {
      setSwitchResult({
        ok: false,
        text: `${justSaved ? "模型已保存，但没切换成功" : "没切换成功"}：${result.text}`,
        retry: { target, name, justSaved },
        epoch: switchEpoch,
      });
    }
  };

  const saveAndUse = ({ binding, name, note = "" }) => runAction(`bind-${slotId}`, async () => {
    setSwitchResult(null);
    const { provider_id, model_id, expected_binding_scope } = binding || currentBinding;
    let savedRevision = revision;
    if (binding) {
      savedRevision = await putSlotBinding(
        binding,
        cloudLocked ? `已保存 ${name}，${runtimeOverride.lockedReason}${note}` : `已换成 ${name}${note}`,
      );
      if (savedRevision === null) return;
      setPendingSelection(null);
      if (provider_id !== currentBinding.provider_id) setTtsExtrasDirty(false);
    }
    if (cloudSwitchRef.current.canSwitchToCloud) {
      await switchToCloud({ target: { provider_id, model_id, expected_binding_scope, registry_revision: savedRevision }, name, justSaved: Boolean(binding) });
    }
  });

  const droppedFallbackNote = (binding) => (currentBinding.fallback && !binding.fallback ? "；原来的备用模型不适用，已取消" : "");
  const handleConfirmPending = async () => {
    if (isReadonly || controlsBusy || !pendingSelection) return;
    if (pendingProblem) { setErrorMsg(pendingProblem); return; }
    const name = pendingSelection.forEdit
      ? (pendingSelection.modelId ? `改图模型 ${pendingSelection.modelId}` : "跟生图用同一个模型")
      : `${pendingProvider.name} · ${pendingSelection.modelId}`;
    await saveAndUse({ binding: pendingPlan.binding, name });
  };
  const savedProblem = isBound ? slotChoiceProblem({ slotId, provider: boundProvider }) || rescopePlan?.error || "" : "";
  const handleUseSaved = async () => {
    if (savedProblem) { setErrorMsg(savedProblem); return; }
    await saveAndUse({
      binding: rescopePlan?.binding || null,
      name: `${boundProvider.name} · ${currentBinding.model_id}`,
      note: rescopePlan ? droppedFallbackNote(rescopePlan.binding) : "",
    });
  };

  const openSource = (key) => {
    setView(key.startsWith("local:") ? { kind: "local", id: key.slice("local:".length) } : { kind: "provider", id: key });
    setModelQuery("");
    setShowAllFamilies(false);
    setEditingCapModelId("");
    setErrorMsg("");
  };
  const applyLocalSource = (action) => runAction("use-local", async () => {
    setStatusMsg("");
    setLastUndoBinding(null);
    setSwitchResult(null);
    const result = await action();
    setSwitchResult(result.ok || result.changed
      ? { ok: result.ok, text: result.text }
      : { ok: false, text: result.text, retry: { action }, epoch: switchEpoch });
  });
  const retrySwitch = (retry) => (retry.action ? applyLocalSource(retry.action) : runAction(`switch-${slotId}`, () => switchToCloud(retry)));

  const handleUseSource = async (key) => {
    if (key.startsWith("local:")) {
      const source = localSources.find((s) => s.id === key.slice("local:".length));
      if (!source.onUse) { openSource(key); return; }
      await applyLocalSource(source.onUse);
      return;
    }
    const provider = selectProviderById(slotProviders, key);
    if (slotChoiceProblem({ slotId, provider })) { openSource(key); return; }
    if (boundProvider?.id === key) {
      if (boundState.reason) openSource(key);
      else await handleUseSaved();
      return;
    }
    const last = lastModels.get(key);
    const lastEditModel = last?.extras?.edit_model_id || "";
    const problem = last && (
      slotChoiceProblem({ slotId, provider, modelId: last.model_id, auto: true })
      || (lastEditModel && slotChoiceProblem({ slotId, provider, modelId: lastEditModel, forEdit: true, auto: true }))
    );
    const plan = last && !problem ? buildSlotBindingPlan({ slotId, provider, modelId: last.model_id, currentBinding, providers, catalog: effectiveCatalog }) : null;
    if (!plan?.binding) {
      openSource(key);
      if (problem) setErrorMsg(`没有自动用回上次的选择：${problem}`);
      return;
    }
    await saveAndUse({ binding: { ...plan.binding, extras: last.extras }, name: `${provider.name} · ${last.model_id}`, note: droppedFallbackNote(plan.binding) });
  };

  const handleConfirmPendingRef = useRef(handleConfirmPending);
  useEffect(() => { handleConfirmPendingRef.current = handleConfirmPending; });
  useEffect(() => {
    if (!pendingSelection || !pendingProvider || typeof window === "undefined" || typeof document === "undefined") return undefined;
    const onKeyDown = (e) => {
      if (e.isComposing || e.keyCode === 229) return;
      const rootEl = rootRef.current;
      if (!rootEl || !isElementVisible(rootEl) || !isOnTopmostSurface(rootEl)) return;
      const activeEl = document.activeElement;
      if (e.key === "Escape") {
        if (activeEl?.dataset?.keyInput === "true" || (activeEl?.tagName === "INPUT" && activeEl.type === "password")) return;
        const focusedDirty = activeEl?.closest?.('[data-slot-configurator][data-slot-dirty="true"]');
        if (focusedDirty && focusedDirty !== rootEl && isElementVisible(focusedDirty)) return;
        e.preventDefault(); e.stopPropagation(); e.stopImmediatePropagation?.();
        setPendingSelection(null); setErrorMsg("");
        return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
        if (!activeEl || !rootEl.contains(activeEl)) return;
        const isKeyInput = Boolean(activeEl.closest?.("[data-keybar-provider]") && (activeEl.tagName === "INPUT" || activeEl.tagName === "TEXTAREA"))
          || (activeEl.tagName === "INPUT" && activeEl.type === "password");
        const isManualInput = Boolean(activeEl.closest?.("[data-manual-model-row]") && activeEl.tagName === "INPUT");
        if (isKeyInput || isManualInput) return;
        e.preventDefault(); e.stopPropagation(); e.stopImmediatePropagation?.();
        void handleConfirmPendingRef.current();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [pendingSelection, pendingProvider]);

  const handleAddAndStageManualModel = async (provider, rawId) => {
    if (isReadonly || !provider) return;
    const mid = String(rawId || "").trim();
    if (!mid) { setErrorMsg("请输入模型 ID"); return; }
    const precheck = buildSlotBindingPlan({ slotId, provider, modelId: mid, currentBinding, providers, catalog: effectiveCatalog, forEdit: effectiveForEdit });
    if (precheck.error) { setErrorMsg(precheck.error); return; }
    if (!Array.isArray(provider.models) || !provider.models.some((m) => m.id === mid)) {
      const caps = provider.protocol === "typesafe" || requiredCap === "jev" ? [] : (requiredCap ? [requiredCap] : ["chat"]);
      const added = await runAction("add-manual", async () => {
        const res = await upsertAiProviderModel(provider.id, mid, { display_name: null, capability_overrides: caps, expected_registry_revision: revision });
        if (!res.ok || !res.data?.success) { await handleMutationError(res, "添加模型失败"); return false; }
        await notifyAfterMutation(res);
        return true;
      });
      if (!added) return;
    }
    setModelQuery("");
    handleStageModel(provider, mid);
    const full = partitionSlotModels(slotId, provider, { forEdit: effectiveForEdit });
    const modelMap = new Map([...full.matched, ...full.unknown, ...full.hidden].map((m) => [m.id, m]));
    const maker = inferModelMaker(modelMap.get(mid) || mid);
    setMakerManualByProvider((prev) => ({ ...prev, [provider.id]: { ...(prev[provider.id] || {}), [maker]: true } }));
    setRevealAnchorNonce((n) => n + 1);
  };

  const trimmedModelQuery = modelQuery.trim();
  const showFamilyToggle = !trimmedModelQuery && partition.matched.length > 24;
  const latestFilter = useMemo(() => {
    if (!showFamilyToggle) return { visible: partition.matched, collapsedCount: 0 };
    return filterLatestPerFamily(partition.matched, { pinnedIds: new Set([activeBoundModelId, pendingModelIdOnActiveProvider].filter(Boolean)) });
  }, [showFamilyToggle, partition.matched, activeBoundModelId, pendingModelIdOnActiveProvider]);
  const displayedMatched = showFamilyToggle && !showAllFamilies ? latestFilter.visible : partition.matched;
  const collapsedOldCount = showFamilyToggle && !showAllFamilies ? latestFilter.collapsedCount : 0;
  const matchedMakerGroups = useMemo(() => groupModelsByMaker(displayedMatched), [displayedMatched]);
  const useCompactPills = displayedMatched.length > 12;
  const queryExistsExact = Boolean(
    trimmedModelQuery && [...partition.matched, ...partition.unknown, ...partition.hidden].some((m) => m.id.toLowerCase() === trimmedModelQuery.toLowerCase()),
  );
  const activeGroupSummary = useMemo(() => {
    if (!activeBoundModelId) return null;
    const obj = displayedMatched.find((m) => m.id === activeBoundModelId) || null;
    return { modelId: activeBoundModelId, label: obj ? modelShortDisplayName(obj) : modelShortDisplayName(activeBoundModelId), badgeLabel: boundState.label, isOverride: !boundLive };
  }, [activeBoundModelId, displayedMatched, boundState.label, boundLive]);
  const pendingGroupSummary = useMemo(() => {
    if (!pendingModelIdOnActiveProvider) return null;
    const obj = displayedMatched.find((m) => m.id === pendingModelIdOnActiveProvider) || null;
    return { modelId: pendingModelIdOnActiveProvider, label: obj ? modelShortDisplayName(obj) : modelShortDisplayName(pendingModelIdOnActiveProvider) };
  }, [pendingModelIdOnActiveProvider, displayedMatched]);

  return {
    rootRef, anchorBarRef, snapshot, loading, storeError, forbidden, voiceSync, voiceSyncTimedOut, retryVoiceSyncPoll,
    notifyAfterMutation, isReadonly, isRuntimeOverride, effectiveCatalog, providers, slotDef, currentBinding,
    isBound, boundProvider, canSwitchToCloud, cloudLocked, controlsBusy, scopeStale, boundState, boundLive,
    effectiveForEdit, requiredCap, requiredCapLabel, slotProviders, lastModels, unsupportedSavedProviders,
    activeProvider, openLocalSource, hasSources, screen, view, setView, pendingSelection, setPendingSelection,
    pendingProvider, pendingPlan, pendingProblem, savedProblem, rescopePlan, draftPayload, activeUsedSlots,
    partition, pinnedMismatchBoundModel, modelQuery, setModelQuery, showFamilyToggle, showAllFamilies,
    setShowAllFamilies, displayedMatched, collapsedOldCount, matchedMakerGroups, useCompactPills, queryExistsExact,
    unknownOpen, setUnknownOpen, hiddenOpen, setHiddenOpen, editingCapModelId, setEditingCapModelId,
    activeGroupSummary, pendingGroupSummary,
    anchorModelIdsForGroups: useMemo(() => [activeBoundModelId, pendingModelIdOnActiveProvider].filter(Boolean), [activeBoundModelId, pendingModelIdOnActiveProvider]),
    revealAnchorNonce,
    revealModelIdsForGroups: useMemo(() => [pendingModelIdOnActiveProvider, activeBoundModelId].filter(Boolean), [pendingModelIdOnActiveProvider, activeBoundModelId]),
    makerManualByProvider, setMakerManualByProvider, busyTag, statusMsg, setStatusMsg, errorMsg, setErrorMsg,
    flashKeyProviderId, switchResult, lastUndoBinding, editModelInput, setEditModelInput,
    ttsVoiceDraft, setTtsVoiceDraft, ttsSpeedDraft, setTtsSpeedDraft, ttsPromptDraft, setTtsPromptDraft,
    ttsExtrasDirty, setTtsExtrasDirty, testState, openSource, applyLocalSource, retrySwitch, handleUseSource,
    handleStageModel, handleConfirmPending, handleUseSaved, handleAddAndStageManualModel,
    ...mutations,
  };
}
