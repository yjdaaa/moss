import React, { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Cpu, Download, KeyRound, Sparkles, Zap } from "lucide-react";
import {
  aiProtocolInfo,
  createAiProvider,
  isProviderAllowedForSlot,
  partitionSlotModels,
  refreshAiProviderModels,
  setAiSlotBinding,
} from "../../aiProviders.js";
import { openKeyManagerDrawer, useAiRegistry } from "../../aiRegistryStore.js";
import { voiceApi } from "../../voiceApi.js";
import {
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
} from "../../voiceState.js";
import { focusBuiltinModelTab } from "./BuiltinModelGroup.jsx";
import { restartEffect } from "./shared.js";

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

function findReadyProviderAndModel(slotId, providers, catalog, { localGatewayOnly = false, preferProtocol = "" } = {}) {
  if (!Array.isArray(providers)) return null;
  const candidates = providers.filter((p) => {
    if (!p || !p.enabled) return false;
    if (!isProviderAllowedForSlot(slotId, p, catalog)) return false;
    if (!p.has_key && p.key_requirement !== "optional") return false;
    if (localGatewayOnly && p.protocol !== "local_gateway") return false;
    if (!localGatewayOnly && preferProtocol && p.protocol !== preferProtocol) return false;
    return true;
  });
  for (const prov of candidates) {
    const part = partitionSlotModels(slotId, prov);
    if (part.matched.length > 0) {
      return { provider: prov, modelId: part.matched[0].id };
    }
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
  const { snapshot, catalog, applyMutationResult } = useAiRegistry({ autoLoad: true });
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
    if (!activeBatch || startingId) return;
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
  }, [status, activeBatch, startingId]);

  // 监听 3 条快捷方案本地下载完成，自动收尾套用
  useEffect(() => {
    if (!quickBatch || quickBusyId) return;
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
      void commitQuickPreset(doneBatch.preset, doneBatch.skipCloudCheck);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status, quickBatch, quickBusyId]);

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

    // 检查是否缺云端或本机网关配置（仅当快照就绪时精确判断）
    const missingSlots = [];
    if (preset.llmMode === "local_gateway") {
      const boundLocalGw = llmReady && bindings.voice_llm?.protocol === "local_gateway";
      const availLocalGw = findReadyProviderAndModel("voice_llm", providers, catalog, { localGatewayOnly: true });
      if (!boundLocalGw && !availLocalGw) {
        missingSlots.push({ section: "llm", mode: "local_gateway", label: "本机网关大模型（如 Ollama）" });
      }
    } else if (preset.llmMode === "cloud") {
      const boundCloud = llmReady && bindings.voice_llm?.protocol !== "local_gateway";
      const availCloud = findReadyProviderAndModel("voice_llm", providers, catalog, { localGatewayOnly: false });
      if (!boundCloud && !availCloud) {
        missingSlots.push({ section: "llm", mode: "cloud", label: "云端大模型密钥" });
      }
    }
    if (preset.asrMode === "cloud") {
      const availAsr = asrCloudReady || Boolean(findReadyProviderAndModel("voice_asr", providers, catalog));
      if (!availAsr) {
        missingSlots.push({ section: "asr", mode: "cloud", label: "云端语音识别密钥" });
      }
    }
    if (preset.ttsMode === "cloud") {
      const availTts =
        (ttsCloudReady && bindings.voice_tts?.protocol !== "edge_tts") ||
        Boolean(
          providers.some(
            (p) =>
              p?.enabled &&
              p.protocol !== "edge_tts" &&
              (p.has_key || p.key_requirement === "optional") &&
              isProviderAllowedForSlot("voice_tts", p, catalog) &&
              partitionSlotModels("voice_tts", p).matched.length > 0,
          ),
        );
      if (!availTts) {
        missingSlots.push({ section: "tts", mode: "cloud", label: "云端语音合成密钥" });
      }
    }

    return { resolvedLocal, localIds, missingLocal, missingBytes, active, missingSlots };
  };

  const commitQuickPreset = async (preset, skipCloudCheck = false) => {
    const info = evaluateQuickPreset(preset);
    setQuickGuide(null);
    setQuickFeedback(null);

    if (!skipCloudCheck && info.missingSlots.length > 0) {
      setQuickGuide({
        preset,
        missingSlots: info.missingSlots,
        hasLocalPart: Object.keys(info.resolvedLocal).length > 0,
      });
      return;
    }

    if (info.missingLocal.length > 0 && downloadModel) {
      setQuickBatch({ id: preset.id, preset, modelIds: info.localIds, skipCloudCheck });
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

    setQuickBusyId(preset.id);
    setBusy(`local-save-quick-${preset.id}`);
    try {
      let currentRev = Number.isSafeInteger(snapshot?.registry_revision) ? snapshot.registry_revision : 0;

      // 如有需要，先在统一注册表里绑定就绪的本机网关 / 云端 / 免密 Edge
      const tryBindSlot = async (slotId, target) => {
        if (!target?.provider || !target.modelId) return;
        const bindRes = await setAiSlotBinding(
          slotId,
          {
            mode: "registry_ref",
            provider_id: target.provider.id,
            model_id: target.modelId,
            expected_binding_scope: target.provider.binding_scope,
            extras: {},
          },
          currentRev,
        );
        if (bindRes?.ok && bindRes.data?.success) {
          await applyMutationResult(bindRes, { sync: false });
          if (Number.isSafeInteger(bindRes.data?.result?.registry_revision)) {
            currentRev = bindRes.data.result.registry_revision;
          } else {
            currentRev += 1;
          }
        }
      };

      if (!skipCloudCheck && snapshot) {
        if (preset.llmMode === "local_gateway" && bindings.voice_llm?.protocol !== "local_gateway") {
          const target = findReadyProviderAndModel("voice_llm", providers, catalog, { localGatewayOnly: true });
          await tryBindSlot("voice_llm", target);
        } else if (preset.llmMode === "cloud" && (!voiceBindingReady(bindings.voice_llm) || bindings.voice_llm?.protocol === "local_gateway")) {
          const target = findReadyProviderAndModel("voice_llm", providers, catalog, { localGatewayOnly: false });
          await tryBindSlot("voice_llm", target);
        }

        if (preset.ttsMode === "edge" && bindings.voice_tts?.protocol !== "edge_tts") {
          let edgeProv = providers.find((p) => p?.protocol === "edge_tts" && p.enabled);
          if (!edgeProv) {
            const createRes = await createAiProvider({
              name: "微软 Edge 在线朗读",
              protocol: "edge_tts",
              vendor_id: "edge_tts",
              region_id: "default",
              gateway_preset: null,
              enabled: true,
              base_url: aiProtocolInfo("edge_tts")?.defaultBaseUrl || "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1",
              key_requirement: "optional",
              api_key: null,
              expected_registry_revision: currentRev,
            });
            if (createRes?.ok && createRes.data?.success) {
              edgeProv = createRes.data.result?.data || null;
              await applyMutationResult(createRes, { sync: false });
              if (Number.isSafeInteger(createRes.data?.result?.registry_revision)) {
                currentRev = createRes.data.result.registry_revision;
              } else {
                currentRev += 1;
              }
              if (edgeProv?.id) {
                const refRes = await refreshAiProviderModels(edgeProv.id);
                if (refRes?.ok && refRes.data?.success) {
                  await applyMutationResult(refRes, { sync: false });
                }
              }
            }
          }
          if (edgeProv?.binding_scope) {
            await tryBindSlot("voice_tts", { provider: edgeProv, modelId: "edge-tts" });
          }
        } else if (preset.ttsMode === "cloud" && (!voiceBindingReady(bindings.voice_tts) || bindings.voice_tts?.protocol === "edge_tts")) {
          const nonEdge = providers.find(
            (p) =>
              p?.enabled &&
              p.protocol !== "edge_tts" &&
              (p.has_key || p.key_requirement === "optional") &&
              isProviderAllowedForSlot("voice_tts", p, catalog) &&
              partitionSlotModels("voice_tts", p).matched.length > 0,
          );
          if (nonEdge) {
            await tryBindSlot("voice_tts", {
              provider: nonEdge,
              modelId: partitionSlotModels("voice_tts", nonEdge).matched[0].id,
            });
          }
        }

        if (preset.asrMode === "cloud" && !voiceBindingReady(bindings.voice_asr)) {
          const target = findReadyProviderAndModel("voice_asr", providers, catalog);
          await tryBindSlot("voice_asr", target);
        }
      }

      const patch = {};
      if (info.resolvedLocal.vad) {
        patch.vad = true;
        patch.vad_model = info.resolvedLocal.vad;
      }
      if (preset.asrMode === "local" && info.resolvedLocal.asr) {
        patch.asr = true;
        patch.asr_model = info.resolvedLocal.asr;
      } else if (preset.asrMode === "cloud") {
        patch.asr = false;
      }
      if (preset.ttsMode === "local" && info.resolvedLocal.tts) {
        patch.tts = true;
        patch.tts_model = info.resolvedLocal.tts;
      } else if (preset.ttsMode === "edge" || preset.ttsMode === "cloud") {
        patch.tts = false;
      }

      const next = await voiceApi.localSave(patch);
      if (next) {
        setStatus(next);
        onAppliedRef.current?.(next, patch);
      }
      setQuickFeedback({
        ok: true,
        text: `已套用「${preset.title}」 · ${restartEffect(next)}`,
      });
    } catch (err) {
      setQuickFeedback({ ok: false, text: `套用失败：${voiceErrorText(err)}` });
    } finally {
      setQuickBusyId("");
      setBusy("");
    }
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
          const btnLabel = info.active
            ? "正在用"
            : isDownloading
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
                  <span className="voice-inuse-pill">正在用</span>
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
            「{quickGuide.preset.title}」还缺：{quickGuide.missingSlots.map((s) => s.label).join("、")}。
          </span>
          <span className="voice-actions">
            <button
              type="button"
              className="btn btn-primary btn-sm"
              id="voice-scheme-guide-goto"
              onClick={() => {
                const first = quickGuide.missingSlots[0];
                setQuickGuide(null);
                if (first) focusBuiltinModelTab(first.section, first.mode);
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
