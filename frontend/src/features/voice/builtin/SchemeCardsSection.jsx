import React, { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Cpu, Download, KeyRound, Sparkles, Zap } from "lucide-react";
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
import { getAiRegistryState, openKeyManagerDrawer, useAiRegistry } from "../../../shared/ai/aiRegistryStore.js";
import { boundSlotState, providerNeedsKey, selectedSourceLabel } from "../../../shared/ai/slotSourceState.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { chainSamples, saveTests } from "../../../shared/ai/modelTestHistory.js";
import {
  COLAB_TTS_LOCKED_TEXT,
  SCHEME_NEED_DOWNLOAD_TEXT,
  VOICE_SCHEME_CARDS,
  comboMissingModels,
  comboModelIds,
  comboPatch,
  formatBytes,
  readSchemeLatencies,
  schemeCardView,
  schemeComboKey,
  voiceBindingReady,
  voiceErrorText,
  writeSchemeLatency,
} from "../../../shared/voice/voiceState.js";
import { focusBuiltinModelGroup } from "./BuiltinModelGroup.jsx";
import { restartEffect, voiceIdleReason } from "./shared.js";
import { applyBuiltinSources } from "./sourceSwitch.js";

const QUICK_HYBRID_PRESETS = [
  {
    id: "offline",
    title: "全本地离线",
    summary: "本机识别 · 本机网关对话 · 本机合成，录音不出电脑",
    Icon: Cpu,
    localTargets: { vad: "silero_vad_v6", asr: "sense_voice", tts: "kokoro" },
    llmMode: "local_gateway",
    ttsMode: "local",
    asrMode: "local",
  },
  {
    id: "balanced",
    title: "本机识别 + 云端对话 + 免费朗读",
    summary: "录音留本机 · 云端对话 · Edge 免费朗读（推荐）",
    Icon: Sparkles,
    localTargets: { vad: "silero_vad_v6", asr: "sense_voice" },
    llmMode: "cloud",
    ttsMode: "edge",
    asrMode: "local",
  },
  {
    id: "cloud",
    title: "全云端低延迟",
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
/** 方案里某一路要走云端时，哪些供应商算数；本地那几路不在里面。 */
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

/** 已填好密钥、有匹配模型的第一家。 */
function findReadyProviderAndModel(slotId, providers, catalog, accepts) {
  for (const provider of providers) {
    if (!provider.enabled || providerNeedsKey(provider) || !accepts(provider)) continue;
    if (!isProviderAllowedForSlot(slotId, provider, catalog)) continue;
    const [model] = partitionSlotModels(slotId, provider).matched;
    if (model) return { provider, modelId: model.id };
  }
  return null;
}

/**
 * 紧凑低高度版「一键套用方案」：
 * - 上层：3 条扁平低高度整链快捷方案条（紧凑标题 + 一句短摘要 + 小操作按钮，垂直占位极小），支持缺本地模型自动下载、缺云端密钥原地引导；
 * - 下层：默认折叠的「只换本机的判停、识别和合成（4 套）」，展开后为紧凑扁平方案条，保留一键下载并套用、本机试跑与真机实测耗时。
 */
export function SchemeCardsSection({ builtin, onApplied, downloadModel }) {
  const { status, busy, refresh, setStatus, setBusy } = builtin;
  const { snapshot, catalog, refresh: refreshRegistry, applyMutationResult } = useAiRegistry({ autoLoad: true });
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

  // 等待后台下载期间加密轮询，保证进度百分比及时更新并在全部下完后立即套用
  useEffect(() => {
    if ((!activeBatch && !quickBatch) || !refresh) return undefined;
    const timer = setInterval(() => {
      if (typeof document === "undefined" || !document.hidden) {
        void refresh();
      }
    }, 800);
    return () => clearInterval(timer);
  }, [activeBatch, quickBatch, refresh]);

  // 监听 4 套本地组合后台下载完成或失败，自动套用目标方案
  useEffect(() => {
    if (!activeBatch || startingId || busy) return;
    const scheme = VOICE_SCHEME_CARDS.find((item) => item.id === activeBatch.id);
    if (!scheme) {
      setActiveBatch(null);
      return;
    }
    const list = Array.isArray(status?.local?.models) ? status.local.models : [];
    if (list.length === 0) return;

    const requiredIds = comboModelIds(scheme);
    const failed = list.find(
      (m) => requiredIds.includes(m?.id) && !m?.installed && m?.progress?.state === "failed",
    );
    if (failed) {
      setActiveBatch(null);
      setErrors((prev) => ({
        ...prev,
        [scheme.id]: failed.progress?.message || `${failed.label || failed.id} 下载失败，请检查网络后重试`,
      }));
      return;
    }
    const cancelled = list.find(
      (m) => requiredIds.includes(m?.id) && !m?.installed && m?.progress?.state === "cancelled",
    );
    if (cancelled) {
      setActiveBatch(null);
      return;
    }
    if (comboMissingModels(scheme, list).length === 0) {
      setActiveBatch(null);
      void applySchemeNow(scheme);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, activeBatch, startingId, busy]);

  // 监听 3 条快捷方案本地下载完成，自动收尾套用
  useEffect(() => {
    if (!quickBatch || quickBusyId || busy) return;
    const list = Array.isArray(status?.local?.models) ? status.local.models : [];
    if (list.length === 0) return;
    const failed = list.find(
      (m) => quickBatch.modelIds.includes(m?.id) && !m?.installed && m?.progress?.state === "failed",
    );
    if (failed) {
      setQuickBatch(null);
      setQuickFeedback({ ok: false, text: failed.progress?.message || `${failed.label || failed.id} 下载失败` });
      return;
    }
    const cancelled = list.find(
      (m) => quickBatch.modelIds.includes(m?.id) && !m?.installed && m?.progress?.state === "cancelled",
    );
    if (cancelled) {
      setQuickBatch(null);
      return;
    }
    const stillMissing = quickBatch.modelIds.some((id) => !list.find((m) => m?.id === id)?.installed);
    if (!stillMissing) {
      const doneBatch = quickBatch;
      setQuickBatch(null);
      void commitQuickPreset(doneBatch.preset, doneBatch.localOnly);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, quickBatch, quickBusyId, busy]);

  const handleUse = async (scheme) => {
    setErrors((prev) => {
      const copy = { ...prev };
      delete copy[scheme.id];
      return copy;
    });
    setNotes((prev) => {
      const copy = { ...prev };
      delete copy[scheme.id];
      return copy;
    });

    const missing = comboMissingModels(scheme, models);
    if (missing.length === 0) {
      await applySchemeNow(scheme);
      return;
    }

    const batchIds = missing.map((m) => m.id);
    setActiveBatch({ id: scheme.id, batchIds });
    setStartingId(scheme.id);
    const toStart = missing.filter((m) => !m.downloading);
    try {
      let latestStatus = status;
      if (toStart.length > 0) {
        const results = await Promise.all(toStart.map((m) => downloadModel(m.id)));
        if (results.some((res) => !res)) {
          setActiveBatch(null);
          return;
        }
        for (const res of results) latestStatus = res;
      }
      const latestModels = Array.isArray(latestStatus?.local?.models) ? latestStatus.local.models : models;
      if (latestModels.length > 0 && comboMissingModels(scheme, latestModels).length === 0) {
        setActiveBatch(null);
        setStartingId("");
        await applySchemeNow(scheme);
        return;
      }
    } catch (err) {
      setActiveBatch(null);
      setErrors((prev) => ({ ...prev, [scheme.id]: voiceErrorText(err) }));
    } finally {
      setStartingId("");
    }
  };

  const handleTest = async (scheme) => {
    const missing = comboMissingModels(scheme, models);
    if (missing.length > 0) {
      setErrors((prev) => {
        const copy = { ...prev };
        delete copy[scheme.id];
        return copy;
      });
      setNotes((prev) => ({ ...prev, [scheme.id]: SCHEME_NEED_DOWNLOAD_TEXT }));
      return;
    }

    setErrors((prev) => {
      const copy = { ...prev };
      delete copy[scheme.id];
      return copy;
    });
    setNotes((prev) => {
      const copy = { ...prev };
      delete copy[scheme.id];
      return copy;
    });
    setTestingId(scheme.id);
    try {
      const res = await voiceApi.builtinModelsTest("chain", { local_override: comboPatch(scheme) });
      saveTests(chainSamples(status, res, comboPatch(scheme)));
      if (res?.ok && typeof res.first_audio_ms === "number" && Number.isFinite(res.first_audio_ms)) {
        const key =
          typeof res.combo_key === "string" && res.combo_key.trim()
            ? res.combo_key.trim()
            : res.combo_key === null
              ? ""
              : schemeComboKey(scheme, status);
        if (key) {
          setLatencies((prev) => writeSchemeLatency(key, res.first_audio_ms, null, prev));
        }
        void refresh?.();
      } else {
        setErrors((prev) => ({
          ...prev,
          [scheme.id]: String(res?.detail || "试跑未通过，请先检查上方大模型配置").trim(),
        }));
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
    const missingLocal = localIds
      .map((id) => models.find((m) => m?.id === id))
      .filter((m) => m && !m.installed);
    const missingBytes = missingLocal.reduce((acc, m) => acc + (Number(m.size) || 0), 0);

    const colabOff = !status?.local?.colab?.active;
    const llmReady = voiceBindingReady(bindings.voice_llm);
    const asrCloudReady = voiceBindingReady(bindings.voice_asr);
    const ttsCloudReady = voiceBindingReady(bindings.voice_tts);

    let active = false;
    if (colabOff) {
      if (preset.id === "offline") {
        active = Boolean(
          localSettings.asr &&
            localSettings.tts &&
            llmReady &&
            bindings.voice_llm?.protocol === "local_gateway",
        );
      } else if (preset.id === "balanced") {
        active = Boolean(
          localSettings.asr &&
            !localSettings.tts &&
            llmReady &&
            bindings.voice_llm?.protocol !== "local_gateway" &&
            ttsCloudReady &&
            bindings.voice_tts?.protocol === "edge_tts",
        );
      } else if (preset.id === "cloud") {
        active = Boolean(
          !localSettings.asr &&
            !localSettings.tts &&
            asrCloudReady &&
            llmReady &&
            ttsCloudReady &&
            bindings.voice_tts?.protocol !== "edge_tts",
        );
      }
    }

    // 免密 Edge 会自动接入，不算缺
    const missingSlots = cloudRequirements(preset).filter(({ section, missing, accepts }) => {
      if (!missing) return false;
      const slotId = `voice_${section}`;
      const boundProvider = voiceBindingReady(bindings[slotId]) && selectProviderById(providers, bindings[slotId].provider_id);
      return !(boundProvider && accepts(boundProvider)) && !findReadyProviderAndModel(slotId, providers, catalog, accepts);
    });

    return { resolvedLocal, localIds, missingLocal, missingBytes, active, missingSlots };
  };

  const commitQuickPreset = async (preset, localOnly = false) => {
    if (applyingGuardRef.current) return;
    const info = evaluateQuickPreset(preset);
    setQuickGuide(null);
    setQuickFeedback(null);

    if (!localOnly && info.missingSlots.length > 0) {
      setQuickGuide({
        preset,
        missingSlots: info.missingSlots,
        hasLocalPart: Object.keys(info.resolvedLocal).length > 0,
      });
      return;
    }

    if (info.missingLocal.length > 0 && downloadModel) {
      setQuickBatch({ id: preset.id, preset, modelIds: info.localIds, localOnly });
      setQuickBusyId(preset.id);
      try {
        const toStart = info.missingLocal.filter((m) => !m.downloading);
        if (toStart.length > 0) {
          const results = await Promise.all(toStart.map((m) => downloadModel(m.id)));
          if (results.some((res) => !res)) {
            setQuickBatch(null);
            return;
          }
        }
        setQuickFeedback({
          ok: true,
          text: `正在下载「${preset.title}」所需的 ${info.missingLocal.length} 个本地模型，完成后自动套用…`,
        });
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

  /**
   * 按顺序做完一套快捷方案，返回 `{ ok, text }`。每一步都用账本当前的版本写入；
   * 哪一步没成就停在哪，最后才改运行来源。已经做好的会留着，再点一次从没做的接着来。
   */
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
      // 方案卡片上的数据可能已经旧了，先拿最新账本再决定要补哪几步
      if (!await refreshRegistry({ silent: true, force: true })) {
        return { ok: false, text: `没有套用「${preset.title}」：读不到最新的模型配置，什么都没改，请重试` };
      }
      const edge = ledger().providers.find(isEdge);
      if (preset.ttsMode === "edge" && !edge) {
        steps.push({
          name: "接入微软 Edge 在线朗读",
          run: async () => write(await createAiProvider({
            name: "微软 Edge 在线朗读",
            protocol: "edge_tts",
            vendor_id: "edge_tts",
            region_id: "default",
            gateway_preset: null,
            enabled: true,
            base_url: aiProtocolInfo("edge_tts").defaultBaseUrl,
            key_requirement: "optional",
            api_key: null,
            expected_registry_revision: ledger().registry_revision,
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
          // 新地址只能由用户在那张卡片上确认，这里不顺带认下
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
              mode: "registry_ref",
              provider_id: found.provider.id,
              model_id: found.modelId,
              expected_binding_scope: found.provider.binding_scope,
              extras: {},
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

  const localSchemeViews = VOICE_SCHEME_CARDS.map((scheme) =>
    schemeCardView(scheme, status, {
      latencies,
      activeBatch,
      startingId,
      applyingId,
      testingId,
      errors,
      notes,
      busy,
    }),
  );
  const activeLocalScheme = localSchemeViews.find((v) => v.active) || null;

  return (
    <div className="voice-scheme-section" id="voice-scheme-cards">
      <div className="voice-scheme-head">
        <b>一键套用方案</b>
        <span className="voice-muted">快速套用整套搭配，随时可单独微调任意一路</span>
      </div>

      {/* 紧凑扁平 3 列快捷条（低高度单/双行布局，不占屏） */}
      <div className="voice-scheme-strip-grid" id="voice-scheme-quick-strips">
        {QUICK_HYBRID_PRESETS.map((preset) => {
          const info = evaluateQuickPreset(preset);
          const Icon = preset.Icon;
          const isDownloading = quickBatch?.id === preset.id;
          const isBusy = quickBusyId === preset.id;
          const btnLabel = isDownloading
            ? "下载中…"
            : isBusy
              ? "使用中…"
              : info.missingSlots.length > 0
                ? "补配置并使用"
                : info.missingLocal.length > 0
                  ? `下载 ${formatBytes(info.missingBytes)}`
                  : "使用这套方案";
          return (
            <div
              key={preset.id}
              id={`voice-scheme-quick-${preset.id}`}
              className={`voice-scheme-strip${info.active ? " is-active" : ""}`}
            >
              <div className="voice-scheme-strip-top">
                <span className="voice-scheme-strip-title">
                  <Icon size={13} className="voice-scheme-strip-ico" aria-hidden="true" />
                  <b>{preset.title}</b>
                </span>
                {info.active ? (
                  <span className="voice-inuse-pill">{selectedSourceLabel({ idle: Boolean(voiceIdleReason(status)) })}</span>
                ) : (
                  <button
                    type="button"
                    className={`btn ${info.missingSlots.length > 0 ? "btn-ghost" : "btn-primary"} btn-sm voice-scheme-strip-btn`}
                    id={`voice-scheme-quick-apply-${preset.id}`}
                    disabled={Boolean(busy || quickBusyId || isDownloading)}
                    onClick={() => void commitQuickPreset(preset, false)}
                  >
                    {info.missingLocal.length > 0 && info.missingSlots.length === 0 ? (
                      <Download size={11} aria-hidden="true" />
                    ) : null}
                    {btnLabel}
                  </button>
                )}
              </div>
              <div className="voice-scheme-strip-desc">{preset.summary}</div>
            </div>
          );
        })}
      </div>

      {/* 缺云端密钥 / 本机网关的原地轻量引导（不跳走页面） */}
      {quickGuide && (
        <div className="voice-hint voice-hint--warn voice-inline voice-scheme-guide" id="voice-scheme-quick-guide" role="status">
          <span>
            「{quickGuide.preset.title}」还缺：{quickGuide.missingSlots.map((s) => s.missing).join("、")}。
          </span>
          <span className="voice-actions">
            <button
              type="button"
              className="btn btn-primary btn-sm"
              id="voice-scheme-guide-goto"
              onClick={() => {
                const first = quickGuide.missingSlots[0];
                setQuickGuide(null);
                if (first) focusBuiltinModelGroup(first.section);
              }}
            >
              原地去配置
            </button>
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              onClick={() => openKeyManagerDrawer({ openAdd: true })}
            >
              <KeyRound size={12} aria-hidden="true" /> 管理密钥
            </button>
            {quickGuide.hasLocalPart && (
              <button
                type="button"
                className="voice-link-btn"
                onClick={() => void commitQuickPreset(quickGuide.preset, true)}
              >
                先只套用本机部分
              </button>
            )}
          </span>
        </div>
      )}

      {quickFeedback && (
        <div
          className={`voice-hint voice-hint--${quickFeedback.ok ? "ok" : "warn"}`}
          id="voice-scheme-quick-feedback"
          role="status"
        >
          {quickFeedback.text}
        </div>
      )}

      {/* 折叠入口：只换本机的判停、识别和合成（4 套） */}
      <details className="voice-scheme-local-fold" id="voice-scheme-local-fold">
        <summary>
          <ChevronDown size={14} className="voice-scheme-fold-arrow" aria-hidden="true" />
          <span>只换本机的判停、识别和合成（4 套）</span>
          {activeLocalScheme && <span className="voice-inuse-pill">{activeLocalScheme.title}</span>}
          <small className="voice-muted">沿用当前大模型，支持一键下载缺失模型与实测耗时</small>
        </summary>
        <div className="voice-scheme-grid voice-scheme-grid--compact">
          {VOICE_SCHEME_CARDS.map((scheme, idx) => {
            const view = localSchemeViews[idx];
            return (
              <div
                key={view.id}
                id={`voice-scheme-card-${view.id}`}
                className={`voice-scheme-card voice-scheme-card--compact${view.active ? " is-active" : ""}`}
              >
                <div className="voice-scheme-card-top">
                  <b className="voice-scheme-title">{view.title}</b>
                  <div
                    className={`voice-scheme-measured${view.measured ? " is-measured" : ""}`}
                    id={`voice-scheme-measured-${view.id}`}
                    data-source={view.measuredSource}
                    title={view.measuredHint || undefined}
                  >
                    {view.measuredText}
                  </div>
                </div>
                <div className="voice-scheme-models">
                  {view.modelSegments.map((seg) => (
                    <span className="voice-scheme-seg" key={seg}>
                      {seg}
                    </span>
                  ))}
                </div>
                {view.sceneNote && (
                  <div className="voice-scheme-pub" id={`voice-scheme-desc-${view.id}`}>
                    {view.sceneNote}
                  </div>
                )}
                {view.errorText && (
                  <div className="voice-scheme-feedback voice-bad" id={`voice-scheme-error-${view.id}`} role="alert">
                    {view.errorText}
                  </div>
                )}
                {!view.errorText && view.noteText && (
                  <div className="voice-scheme-feedback voice-muted" id={`voice-scheme-note-${view.id}`} role="status">
                    {view.noteText}
                  </div>
                )}
                <div className="voice-scheme-actions">
                  <button
                    type="button"
                    className={`btn ${view.primaryButton.state === "active" ? "btn-ghost" : "btn-primary"} btn-sm`}
                    id={`voice-scheme-apply-${view.id}`}
                    disabled={view.primaryButton.disabled}
                    onClick={() => void handleUse(scheme)}
                  >
                    {view.primaryButton.label}
                  </button>
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    id={`voice-scheme-test-${view.id}`}
                    disabled={view.testButton.disabled}
                    onClick={() => void handleTest(scheme)}
                  >
                    {view.testButton.label}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </details>
    </div>
  );
}
