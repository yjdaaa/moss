// 一键套用方案业务逻辑钩子（3 套整链快捷方案 + 4 套本地组合 + 缺模型自动下载并收尾套用）。
import { useEffect, useMemo, useRef, useState } from "react";
import { Cpu, Cloud, Zap } from "lucide-react";
import {
  aiProtocolInfo,
  aiProviderErrorMessage,
  bindingScopeStale,
  createAiProvider,
  isProviderAllowedForSlot,
  partitionSlotModels,
  refreshAiProviderModels,
  selectProviderById,
  setAiSlotBinding,
} from "../../../shared/ai/aiProviders.js";
import { getAiRegistryState, useAiRegistry } from "../../../shared/ai/aiRegistryStore.js";
import { boundSlotState, providerNeedsKey } from "../../../shared/ai/slotSourceState.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { chainSamples, saveTests } from "../../../shared/ai/modelTestHistory.js";
import {
  COLAB_TTS_LOCKED_TEXT,
  SCHEME_NEED_DOWNLOAD_TEXT,
  VOICE_SCHEME_CARDS,
  comboMissingModels,
  comboModelIds,
  comboPatch,
  readSchemeLatencies,
  schemeCardView,
  schemeComboKey,
  voiceBindingReady,
  voiceErrorText,
  writeSchemeLatency,
} from "../../../shared/voice/voiceState.js";
import { restartEffect } from "./shared.js";
import { applyBuiltinSources } from "./sourceSwitch.js";

export const QUICK_HYBRID_PRESETS = [
  {
    id: "offline",
    title: "全在本机",
    shortDesc: "断网可用 · 录音不出电脑",
    summary: "本机识别 · 本机网关对话 · 本机合成，录音不出电脑",
    Icon: Cpu,
    localTargets: { vad: "silero_vad_v6", asr: "sense_voice", tts: "kokoro" },
    llmMode: "local_gateway",
    ttsMode: "local",
    asrMode: "local",
  },
  {
    id: "balanced",
    title: "本机听 · 云端想",
    shortDesc: "推荐 · 录音留本机、免费朗读",
    summary: "录音留本机 · 云端对话 · Edge 免费朗读（推荐）",
    Icon: Cloud,
    localTargets: { vad: "silero_vad_v6", asr: "sense_voice" },
    llmMode: "cloud",
    ttsMode: "edge",
    asrMode: "local",
  },
  {
    id: "cloud",
    title: "全在云端",
    shortDesc: "不占电脑 · 云端识别对话合成",
    summary: "不占电脑算力 · 云端识别 + 对话 + 合成",
    Icon: Zap,
    localTargets: {},
    llmMode: "cloud",
    ttsMode: "cloud",
    asrMode: "cloud",
  },
];

function resolveLocalModelId(preferredId, kind, models) {
  if (!preferredId) return "";
  if (models.some((m) => m?.id === preferredId)) return preferredId;
  const fallback = models.find((m) => m?.kind === kind && m.installed) || models.find((m) => m?.kind === kind);
  return fallback?.id || preferredId;
}

const isLocalGateway = (provider) => provider.protocol === "local_gateway";
const isEdge = (provider) => provider.protocol === "edge_tts";

function cloudRequirements(preset) {
  return [
    preset.llmMode === "local_gateway"
      ? { section: "llm", label: "大模型", missing: "本机网关大模型（如 Ollama）", accepts: isLocalGateway }
      : { section: "llm", label: "大模型", missing: "云端大模型密钥", accepts: (p) => !isLocalGateway(p) },
    preset.ttsMode === "edge" ? { section: "tts", label: "语音合成", missing: "", accepts: isEdge } : null,
    preset.ttsMode === "cloud" ? { section: "tts", label: "语音合成", missing: "云端语音合成密钥", accepts: (p) => !isEdge(p) } : null,
    preset.asrMode === "cloud" ? { section: "asr", label: "语音识别", missing: "云端语音识别密钥", accepts: () => true } : null,
  ].filter(Boolean);
}

function findReadyProviderAndModel(slotId, providers, catalog, accepts) {
  for (const provider of providers) {
    if (!provider.enabled || providerNeedsKey(provider) || !accepts(provider)) continue;
    if (!isProviderAllowedForSlot(slotId, provider, catalog)) continue;
    const [model] = partitionSlotModels(slotId, provider).matched;
    if (model) return { provider, modelId: model.id };
  }
  return null;
}

export function useVoiceSchemes({ builtin, onApplied, downloadModel }) {
  const { status, busy, refresh, setStatus, setBusy } = builtin;
  const { snapshot, catalog, error, forbidden, refresh: refreshRegistry, applyMutationResult } = useAiRegistry({ autoLoad: true });
  // 账本还没读到时“没有供应商”只是还不知道，不能据此说缺密钥
  const registryPending = !snapshot && !error && !forbidden;
  const models = useMemo(() => (Array.isArray(status?.local?.models) ? status.local.models : []), [status?.local?.models]);
  const localSettings = status?.local?.settings || {};
  const bindings = status?.registry_bindings || {};
  const providers = useMemo(() => (Array.isArray(snapshot?.providers) ? snapshot.providers : []), [snapshot?.providers]);

  const [latencies, setLatencies] = useState(() => readSchemeLatencies());
  const [activeBatch, setActiveBatch] = useState(null);
  const [quickBatch, setQuickBatch] = useState(null);
  const [startingId, setStartingId] = useState("");
  const [applyingId, setApplyingId] = useState("");
  const [testingId, setTestingId] = useState("");
  const [quickBusyId, setQuickBusyId] = useState("");
  const [quickGuide, setQuickGuide] = useState(null);
  const [quickFeedback, setQuickFeedback] = useState(null);
  const [errors, setErrors] = useState({});
  const [notes, setNotes] = useState({});
  const applyingGuardRef = useRef(false);
  const onAppliedRef = useRef(onApplied);
  onAppliedRef.current = onApplied;

  const applySchemeNow = async (scheme) => {
    if (applyingGuardRef.current) return;
    applyingGuardRef.current = true;
    setApplyingId(scheme.id);
    setBusy(`local-save-scheme-${scheme.id}`);
    try {
      const patch = comboPatch(scheme);
      const next = await voiceApi.localSave(patch);
      if (next) {
        setStatus(next);
        onAppliedRef.current?.(next, patch);
      }
      setErrors((prev) => {
        const copy = { ...prev };
        delete copy[scheme.id];
        return copy;
      });
      setNotes((prev) => ({ ...prev, [scheme.id]: restartEffect(next) }));
    } catch (err) {
      setErrors((prev) => ({ ...prev, [scheme.id]: voiceErrorText(err) }));
    } finally {
      applyingGuardRef.current = false;
      setApplyingId("");
      setBusy("");
    }
  };

  useEffect(() => {
    if ((!activeBatch && !quickBatch) || !refresh) return undefined;
    const timer = setInterval(() => {
      if (typeof document === "undefined" || !document.hidden) void refresh();
    }, 800);
    return () => clearInterval(timer);
  }, [activeBatch, quickBatch, refresh]);

  useEffect(() => {
    if (!activeBatch || startingId || busy) return;
    const scheme = VOICE_SCHEME_CARDS.find((item) => item.id === activeBatch.id);
    if (!scheme) { setActiveBatch(null); return; }
    const list = Array.isArray(status?.local?.models) ? status.local.models : [];
    if (list.length === 0) return;

    const requiredIds = comboModelIds(scheme);
    const failed = list.find((m) => requiredIds.includes(m?.id) && !m?.installed && m?.progress?.state === "failed");
    if (failed) {
      setActiveBatch(null);
      setErrors((prev) => ({
        ...prev,
        [scheme.id]: failed.progress?.message || `${failed.label || failed.id} 下载失败，请检查网络后重试`,
      }));
      return;
    }
    const cancelled = list.find((m) => requiredIds.includes(m?.id) && !m?.installed && m?.progress?.state === "cancelled");
    if (cancelled) { setActiveBatch(null); return; }
    if (comboMissingModels(scheme, list).length === 0) {
      setActiveBatch(null);
      void applySchemeNow(scheme);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, activeBatch, startingId, busy]);

  useEffect(() => {
    if (!quickBatch || quickBusyId || busy) return;
    const list = Array.isArray(status?.local?.models) ? status.local.models : [];
    if (list.length === 0) return;
    const failed = list.find((m) => quickBatch.modelIds.includes(m?.id) && !m?.installed && m?.progress?.state === "failed");
    if (failed) {
      setQuickBatch(null);
      setQuickFeedback({ ok: false, text: failed.progress?.message || `${failed.label || failed.id} 下载失败` });
      return;
    }
    const cancelled = list.find((m) => quickBatch.modelIds.includes(m?.id) && !m?.installed && m?.progress?.state === "cancelled");
    if (cancelled) { setQuickBatch(null); return; }
    if (!quickBatch.modelIds.some((id) => !list.find((m) => m?.id === id)?.installed)) {
      const doneBatch = quickBatch;
      setQuickBatch(null);
      void commitQuickPreset(doneBatch.preset, doneBatch.localOnly);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, quickBatch, quickBusyId, busy]);

  const handleUse = async (scheme) => {
    setErrors((prev) => { const copy = { ...prev }; delete copy[scheme.id]; return copy; });
    setNotes((prev) => { const copy = { ...prev }; delete copy[scheme.id]; return copy; });

    const missing = comboMissingModels(scheme, models);
    if (missing.length === 0) { await applySchemeNow(scheme); return; }

    setActiveBatch({ id: scheme.id, batchIds: missing.map((m) => m.id) });
    setStartingId(scheme.id);
    const toStart = missing.filter((m) => !m.downloading);
    try {
      let latestStatus = status;
      if (toStart.length > 0) {
        const results = await Promise.all(toStart.map((m) => downloadModel(m.id)));
        if (results.some((res) => !res)) { setActiveBatch(null); return; }
        for (const res of results) latestStatus = res;
      }
      const latestModels = Array.isArray(latestStatus?.local?.models) ? latestStatus.local.models : models;
      if (latestModels.length > 0 && comboMissingModels(scheme, latestModels).length === 0) {
        setActiveBatch(null);
        setStartingId("");
        await applySchemeNow(scheme);
      }
    } catch (err) {
      setActiveBatch(null);
      setErrors((prev) => ({ ...prev, [scheme.id]: voiceErrorText(err) }));
    } finally {
      setStartingId("");
    }
  };

  const handleTest = async (scheme) => {
    if (comboMissingModels(scheme, models).length > 0) {
      setErrors((prev) => { const copy = { ...prev }; delete copy[scheme.id]; return copy; });
      setNotes((prev) => ({ ...prev, [scheme.id]: SCHEME_NEED_DOWNLOAD_TEXT }));
      return;
    }
    setErrors((prev) => { const copy = { ...prev }; delete copy[scheme.id]; return copy; });
    setNotes((prev) => { const copy = { ...prev }; delete copy[scheme.id]; return copy; });
    setTestingId(scheme.id);
    try {
      const res = await voiceApi.builtinModelsTest("chain", { local_override: comboPatch(scheme) });
      saveTests(chainSamples(status, res, comboPatch(scheme)));
      if (res?.ok && typeof res.first_audio_ms === "number" && Number.isFinite(res.first_audio_ms)) {
        const key = typeof res.combo_key === "string" && res.combo_key.trim()
          ? res.combo_key.trim()
          : res.combo_key === null ? "" : schemeComboKey(scheme, status);
        if (key) setLatencies((prev) => writeSchemeLatency(key, res.first_audio_ms, null, prev));
        void refresh?.();
      } else {
        setErrors((prev) => ({ ...prev, [scheme.id]: String(res?.detail || "试跑未通过，请先检查上方大模型配置").trim() }));
      }
    } catch (err) {
      setErrors((prev) => ({ ...prev, [scheme.id]: voiceErrorText(err) }));
    } finally {
      setTestingId("");
    }
  };

  const evaluateQuickPreset = (preset) => {
    const resolvedLocal = {};
    for (const [kind, preferredId] of Object.entries(preset.localTargets)) {
      resolvedLocal[kind] = resolveLocalModelId(preferredId, kind, models);
    }
    const localIds = Object.values(resolvedLocal).filter(Boolean);
    const missingLocal = localIds.map((id) => models.find((m) => m?.id === id)).filter((m) => m && !m.installed);
    const missingBytes = missingLocal.reduce((acc, m) => acc + (Number(m.size) || 0), 0);

    const colabOff = !status?.local?.colab?.active;
    const llmReady = voiceBindingReady(bindings.voice_llm);
    const asrCloudReady = voiceBindingReady(bindings.voice_asr);
    const ttsCloudReady = voiceBindingReady(bindings.voice_tts);

    let active = false;
    if (colabOff) {
      if (preset.id === "offline") {
        active = Boolean(localSettings.asr && localSettings.tts && llmReady && bindings.voice_llm?.protocol === "local_gateway");
      } else if (preset.id === "balanced") {
        active = Boolean(localSettings.asr && !localSettings.tts && llmReady && bindings.voice_llm?.protocol !== "local_gateway" && ttsCloudReady && bindings.voice_tts?.protocol === "edge_tts");
      } else if (preset.id === "cloud") {
        active = Boolean(!localSettings.asr && !localSettings.tts && asrCloudReady && llmReady && ttsCloudReady && bindings.voice_tts?.protocol !== "edge_tts");
      }
    }

    const missingSlots = cloudRequirements(preset).filter(({ section, missing, accepts }) => {
      if (!missing) return false;
      const slotId = `voice_${section}`;
      const boundProvider = voiceBindingReady(bindings[slotId]) && selectProviderById(providers, bindings[slotId].provider_id);
      return !(boundProvider && accepts(boundProvider)) && !findReadyProviderAndModel(slotId, providers, catalog, accepts);
    });

    return { resolvedLocal, localIds, missingLocal, missingBytes, active, missingSlots };
  };

  const runQuickPreset = async (preset, resolvedLocal, localOnly) => {
    const changes = Object.entries(resolvedLocal).map(([section, id]) => ({ section, source: `local:${id}` }));
    const steps = [];
    let effect = "";
    const write = async (res, slot) => {
      if (!res.ok || !res.data?.success) return aiProviderErrorMessage(res);
      await applyMutationResult(res, { sync: false, slot });
      return "";
    };
    const ledger = () => getAiRegistryState().snapshot;

    if (!localOnly) {
      if (status.local?.colab?.active) return { ok: false, text: `没有套用「${preset.title}」：${COLAB_TTS_LOCKED_TEXT}` };
      if (!await refreshRegistry({ silent: true, force: true })) {
        return { ok: false, text: `没有套用「${preset.title}」：读不到最新的模型配置，什么都没改，请重试` };
      }
      const edge = ledger().providers.find(isEdge);
      if (preset.ttsMode === "edge" && !edge) {
        steps.push({
          name: "接入微软 Edge 在线朗读",
          run: async () => write(await createAiProvider({
            name: "微软 Edge 在线朗读", protocol: "edge_tts", vendor_id: "edge_tts", region_id: "default",
            gateway_preset: null, enabled: true, base_url: aiProtocolInfo("edge_tts").defaultBaseUrl,
            key_requirement: "optional", api_key: null, expected_registry_revision: ledger().registry_revision,
          })),
        });
      }
      if (preset.ttsMode === "edge" && !edge?.models.length) {
        steps.push({
          name: "载入 Edge 朗读模型",
          run: async () => write(await refreshAiProviderModels(ledger().providers.find(isEdge).id)),
        });
      }
      for (const { section, label, accepts } of cloudRequirements(preset)) {
        const slotId = `voice_${section}`;
        const change = { section, source: "cloud", target: null };
        changes.push(change);
        const targetOf = (binding) => ({ ...binding, registry_revision: ledger().registry_revision });
        const bound = ledger().slots[slotId];
        const boundProvider = selectProviderById(ledger().providers, bound?.provider_id);
        if (boundProvider && accepts(boundProvider)) {
          if (bindingScopeStale(bound, boundProvider)) {
            return { ok: false, text: `没有套用「${preset.title}」：「${boundProvider.name}」的地址改过，请先在「${label}」里点「使用这个模型」确认` };
          }
          if (boundSlotState({ slotId, binding: bound, provider: boundProvider, runtime: bindings[slotId] }).selected) {
            change.target = targetOf(bound);
            continue;
          }
        }
        steps.push({
          name: `设置${label}`,
          run: async () => {
            const found = findReadyProviderAndModel(slotId, ledger().providers, catalog, accepts);
            if (!found) return "没有已启用、已填密钥的可用模型";
            const binding = {
              mode: "registry_ref", provider_id: found.provider.id, model_id: found.modelId,
              expected_binding_scope: found.provider.binding_scope, extras: {},
            };
            const problem = await write(await setAiSlotBinding(slotId, binding, ledger().registry_revision), slotId);
            if (!problem) change.target = targetOf(binding);
            return problem;
          },
        });
      }
    }
    steps.push({
      name: "切换运行来源",
      run: async () => {
        const result = await applyBuiltinSources(builtin, changes);
        if (!result.ok) return result.text;
        onAppliedRef.current?.(result.status, result.patch);
        effect = result.text;
        return "";
      },
    });

    for (const [index, step] of steps.entries()) {
      const problem = await step.run();
      if (!problem) continue;
      const names = (list) => list.map((item) => item.name).join("、");
      return {
        ok: false,
        text: [
          `没有套用「${preset.title}」：${step.name}没成功（${problem}）`,
          index > 0 ? `已保存：${names(steps.slice(0, index))}` : "",
          `没做：${names(steps.slice(index))}`,
          "再点一次会从没做的接着来",
        ].filter(Boolean).join("；"),
      };
    }
    return { ok: true, text: `已套用「${preset.title}」${localOnly ? "的本机部分" : ""} · ${effect}` };
  };

  const commitQuickPreset = async (preset, localOnly = false) => {
    if (applyingGuardRef.current) return;
    const info = evaluateQuickPreset(preset);
    setQuickGuide(null);
    setQuickFeedback(null);

    if (!localOnly && info.missingSlots.length > 0) {
      setQuickGuide({ preset, missingSlots: info.missingSlots, hasLocalPart: Object.keys(info.resolvedLocal).length > 0 });
      return;
    }

    if (info.missingLocal.length > 0 && downloadModel) {
      setQuickBatch({ id: preset.id, preset, modelIds: info.localIds, localOnly });
      setQuickBusyId(preset.id);
      try {
        const toStart = info.missingLocal.filter((m) => !m.downloading);
        if (toStart.length > 0) {
          const results = await Promise.all(toStart.map((m) => downloadModel(m.id)));
          if (results.some((res) => !res)) { setQuickBatch(null); return; }
        }
        setQuickFeedback({ ok: true, text: `正在下载「${preset.title}」所需的 ${info.missingLocal.length} 个本地模型，完成后自动套用…` });
      } finally {
        setQuickBusyId("");
      }
      return;
    }

    applyingGuardRef.current = true;
    setQuickBusyId(preset.id);
    setBusy(`local-save-quick-${preset.id}`);
    try {
      setQuickFeedback(await runQuickPreset(preset, info.resolvedLocal, localOnly));
    } catch (err) {
      setQuickFeedback({ ok: false, text: `套用失败：${voiceErrorText(err)}` });
    } finally {
      applyingGuardRef.current = false;
      setQuickBusyId("");
      setBusy("");
    }
  };

  const localSchemeViews = VOICE_SCHEME_CARDS.map((scheme) =>
    schemeCardView(scheme, status, {
      latencies, activeBatch, startingId, applyingId, testingId, errors, notes, busy,
    }),
  );

  return {
    quickBatch,
    quickBusyId,
    registryPending,
    registryReady: Boolean(snapshot),
    quickGuide,
    setQuickGuide,
    quickFeedback,
    evaluateQuickPreset,
    commitQuickPreset,
    localSchemeViews,
    handleUse,
    handleTest,
  };
}
