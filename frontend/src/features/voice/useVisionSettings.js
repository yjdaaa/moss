import { useCallback, useEffect, useRef, useState } from "react";
import { VOICE_BUILTIN_STATUS_EVENT, voiceApi } from "../../shared/voice/voiceApi.js";
import {
  extractVoiceCamerasConfig,
  formDirty,
  savedNoteText,
  visionSource,
  visionSourcePatch,
  voiceCamerasForm,
} from "../../shared/voice/voiceState.js";
import { AI_REGISTRY_CHANGED_EVENT } from "../../shared/ai/aiRegistryStore.js";
import { useVoiceSurfaceVisible } from "../../ui/VoiceLayout.jsx";
import { bindingChangedText } from "./builtin/sourceSwitch.js";

const DEFAULTS = {
  source: "auto",
  use_dialog_llm: false,
  keep_in_history: false,
  local_model: "",
};

export const VISION_EFFECT_TEXT = "下次看图时生效";
export const VISION_TOOL_OFF_TEXT = "看图工具已关闭，重新勾选后才会用到";
export const VISION_COLAB_LOCKED_TEXT = "Colab 临时接管中，关闭接管后再选，原配置都还在";

/** 提取会影响视觉理解状态摘要与可用性的内置语音状态签名（大模型 / Colab / 本地模型安装态）。 */
export function visionBuiltinSignal(builtinStatus) {
  if (!builtinStatus || typeof builtinStatus !== "object") return "";
  const slots = builtinStatus.registry_bindings;
  const colab = builtinStatus.local?.colab || {};
  const localModels = Array.isArray(builtinStatus.local?.models)
    ? builtinStatus.local.models.map((item) => `${item?.id || ""}:${Boolean(item?.installed)}:${item?.state || ""}`).join("|")
    : "";
  return JSON.stringify({
    llm: slots?.voice_llm,
    vision: slots?.voice_vision,
    colab: [Boolean(colab.active), Boolean(colab.enabled), colab.url || "", colab.llm_model || ""],
    localModels,
    enabling: builtinStatus.local?.enable_after_download?.vision,
  });
}

export function useVisionSettings({ builtinStatus = null, onStatus = null } = {}) {
  const surfaceVisible = useVoiceSurfaceVisible();
  const [eventBuiltinStatus, setEventBuiltinStatus] = useState(null);
  useEffect(() => {
    if (builtinStatus) return undefined;
    const onSt = (event) => {
      if (event?.detail?.status) setEventBuiltinStatus(event.detail.status);
    };
    window.addEventListener(VOICE_BUILTIN_STATUS_EVENT, onSt);
    return () => window.removeEventListener(VOICE_BUILTIN_STATUS_EVENT, onSt);
  }, [builtinStatus]);
  const effectiveBuiltinStatus = builtinStatus || eventBuiltinStatus;
  const onBuiltinStatus = onStatus || setEventBuiltinStatus;
  const statusSignal = visionBuiltinSignal(effectiveBuiltinStatus);

  const [saved, setSaved] = useState(DEFAULTS);
  const [config, setConfig] = useState(DEFAULTS);
  const [cameras, setCameras] = useState(null);
  const [loaded, setLoaded] = useState(false);
  const [ready, setReady] = useState(false);
  const [unavailable, setUnavailable] = useState("");
  const [dialog, setDialog] = useState({ configured: false, url: "", model: "", vision_support: "unknown" });
  const [resolvedTarget, setResolvedTarget] = useState(null);
  const [registryBinding, setRegistryBinding] = useState(null);
  const [colabOverride, setColabOverride] = useState({ active: false, url: "", model: "" });
  const [localModels, setLocalModels] = useState([]);
  const [runtime, setRuntime] = useState(null);
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [result, setResult] = useState(null);
  const [testResult, setTestResult] = useState(null);
  const [slotDraftDirty, setSlotDraftDirty] = useState(false);

  const dirty = loaded && formDirty(saved, config);
  const groupDirty = dirty || slotDraftDirty;
  const mountedRef = useRef(true);
  const loadedRef = useRef(false);
  const formRef = useRef(null);
  formRef.current = { saved, config };
  const statusSignalRef = useRef(statusSignal);
  statusSignalRef.current = statusSignal;
  const lastSyncedSignalRef = useRef(statusSignal);
  const wasVisibleRef = useRef(surfaceVisible);
  const statusEpochRef = useRef(0);
  const appliedPremiseRef = useRef({ colab: false, keep_in_history: false });

  const handleSlotDraftChange = useCallback((draft) => {
    setSlotDraftDirty(Boolean(draft?.dirty));
  }, []);

  const applyReadOnly = useCallback((state) => {
    setReady(!!state.ready);
    setUnavailable(state.unavailable_reason || "");
    setDialog(state.dialog_llm || { configured: false, url: "", model: "", vision_support: "unknown" });
    setResolvedTarget(state.resolved_target || null);
    setRegistryBinding(state.registry_binding || null);
    setColabOverride(state.colab_override || { active: false, url: "", model: "" });
    setLocalModels(Array.isArray(state.local_models) ? state.local_models : []);
    setRuntime(state.local_runtime || null);
    setCameras(voiceCamerasForm(extractVoiceCamerasConfig(state)));
  }, []);

  const apply = useCallback((state, { keepDrafts = true } = {}) => {
    const raw = state.settings || {};
    const next = {
      source: state.source || raw.source || "auto",
      use_dialog_llm: Boolean(raw.use_dialog_llm),
      keep_in_history: Boolean(raw.keep_in_history),
      local_model: raw.local_model || "",
    };
    appliedPremiseRef.current = {
      colab: Boolean(state.colab_override?.active),
      keep_in_history: Boolean(next.keep_in_history),
    };
    const form = formRef.current;
    const keep = keepDrafts && loadedRef.current;
    const keepImage = keep && form.config.keep_in_history !== form.saved.keep_in_history
      ? form.config.keep_in_history
      : next.keep_in_history;
    setSaved(next);
    setConfig({ ...next, keep_in_history: keepImage });
    applyReadOnly(state);
    loadedRef.current = true;
    setLoaded(true);
  }, [applyReadOnly]);

  const readStatus = useCallback(async () => {
    const epoch = ++statusEpochRef.current;
    const state = await voiceApi.visionStatus();
    return mountedRef.current && epoch === statusEpochRef.current ? state : null;
  }, []);

  const writeSettings = async (settings, extra = null) => {
    statusEpochRef.current += 1;
    try {
      return await voiceApi.visionSave(extra ? { settings, ...extra } : { settings });
    } finally {
      statusEpochRef.current += 1;
    }
  };

  const refreshSilent = useCallback(async () => {
    try {
      const state = await readStatus();
      if (!state) return;
      setLoadError("");
      apply(state);
    } catch {
      // 静默刷新不冲掉当前提示
    }
  }, [apply, readStatus]);
  const refreshSilentRef = useRef(refreshSilent);
  refreshSilentRef.current = refreshSilent;
  const registryRefreshRef = useRef({ inflight: false, queued: false });

  const refreshFromRegistry = useCallback(() => {
    const gate = registryRefreshRef.current;
    const run = () => {
      if (!mountedRef.current || document.hidden) {
        gate.inflight = false;
        gate.queued = false;
        return;
      }
      gate.inflight = true;
      refreshSilentRef.current().finally(() => {
        gate.inflight = false;
        if (!gate.queued || !mountedRef.current || document.hidden) {
          gate.queued = false;
          return;
        }
        gate.queued = false;
        run();
      });
    };
    if (gate.inflight) {
      gate.queued = true;
      return;
    }
    run();
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    readStatus().then((state) => {
      if (!state) return;
      lastSyncedSignalRef.current = statusSignalRef.current;
      apply(state);
    }).catch((e) => {
      if (mountedRef.current) setLoadError(e.message);
    });
    return () => { mountedRef.current = false; };
  }, [apply, readStatus]);

  useEffect(() => {
    if (!surfaceVisible) {
      wasVisibleRef.current = false;
      return undefined;
    }
    const justBecameVisible = !wasVisibleRef.current;
    wasVisibleRef.current = true;
    const signalChanged = Boolean(statusSignal) && statusSignal !== lastSyncedSignalRef.current;
    if (loadedRef.current && (justBecameVisible || signalChanged)) {
      lastSyncedSignalRef.current = statusSignal;
      void refreshSilentRef.current();
    }
    const onVisibility = () => {
      if (!document.hidden && loadedRef.current) void refreshSilentRef.current();
    };
    const canListenDoc = typeof document !== "undefined" && typeof document.addEventListener === "function";
    if (canListenDoc) document.addEventListener("visibilitychange", onVisibility);
    return () => {
      if (canListenDoc) document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [surfaceVisible, statusSignal]);

  useEffect(() => {
    if (!surfaceVisible) return undefined;
    const onRegistry = () => refreshFromRegistry();
    const canListen = typeof window !== "undefined" && typeof window.addEventListener === "function";
    if (canListen) window.addEventListener(AI_REGISTRY_CHANGED_EVENT, onRegistry);
    return () => {
      if (canListen) window.removeEventListener(AI_REGISTRY_CHANGED_EVENT, onRegistry);
    };
  }, [surfaceVisible, refreshFromRegistry]);

  useEffect(() => {
    if (runtime?.state !== "starting") return undefined;
    let alive = true;
    let inFlight = false;
    const timer = setInterval(() => {
      if (inFlight) return;
      inFlight = true;
      readStatus().then((state) => {
        if (!alive || !state) return;
        setLoadError("");
        setRuntime(state.local_runtime || null);
        setReady(!!state.ready);
        setUnavailable(state.unavailable_reason || "");
      }).catch((e) => {
        if (alive) setLoadError(e?.message || "刷新本地视觉模型状态失败");
      }).finally(() => {
        inFlight = false;
      });
    }, 2000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [runtime?.state, readStatus]);

  const savedSource = visionSource(saved);
  const dialogSupport = dialog.vision_support || "unknown";
  const dialogTextOnly = dialogSupport === "text_only";

  const update = (field, value) => {
    setConfig((current) => ({ ...current, [field]: value }));
    setResult(null);
    setTestResult(null);
  };

  const save = async () => {
    setBusy(true);
    setTestResult(null);
    try {
      const state = await writeSettings({
        ...config,
        keep_in_history: !dialogTextOnly && config.keep_in_history,
      });
      if (!mountedRef.current) return;
      apply(state, { keepDrafts: false });
      setResult({ ok: true, text: savedNoteText("视觉设置", VISION_EFFECT_TEXT) });
    } catch (e) {
      if (mountedRef.current) setResult({ ok: false, text: `保存失败：${e.message}` });
      void refreshSilent();
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const test = async () => {
    setTesting(true);
    setTestResult(null);
    try {
      const outcome = await voiceApi.visionTest();
      if (mountedRef.current) setTestResult({ ok: true, text: `测试通过（${outcome.elapsed_ms} ms）：${outcome.preview || "已返回结果"}` });
    } catch (e) {
      if (mountedRef.current) setTestResult({ ok: false, text: e.message || "视觉模型连接失败" });
    } finally {
      if (mountedRef.current) {
        setTesting(false);
        readStatus().then((state) => {
          if (state) applyReadOnly(state);
        }).catch((err) => {
          if (mountedRef.current) setLoadError(err.message);
        });
      }
    }
  };

  const switchSource = async (source, { localModel = "", target = null } = {}) => {
    if (source === "cloud" && (!target?.provider_id || !target?.model_id || !target?.expected_binding_scope)) {
      return { ok: false, changed: true, text: "没有切换：没带上要核对的供应商、模型或地址范围，请重新选择" };
    }
    const movedText = async (state, prefix) => {
      const text = target && await bindingChangedText(state.registry_binding, target);
      return text ? `${prefix}${text}，请重新选择` : "";
    };
    setTestResult(null);
    setResult(null);
    try {
      const fresh = await voiceApi.visionStatus();
      if (!mountedRef.current) return { ok: false, changed: true, text: "没有切换：状态刚更新，请重新选择" };
      const shownColab = Boolean(colabOverride.active);
      const shownKeep = Boolean(saved.keep_in_history);
      const latest = appliedPremiseRef.current;
      const readColab = Boolean(fresh?.colab_override?.active);
      const readKeep = Boolean(fresh?.settings?.keep_in_history);
      if (latest.colab !== shownColab || latest.keep_in_history !== shownKeep || readColab !== shownColab || readKeep !== shownKeep) {
        const state = await readStatus();
        if (state) apply(state);
        const colabNow = state ? Boolean(state.colab_override?.active) : (latest.colab !== shownColab ? latest.colab : readColab);
        const keepNow = state ? Boolean(state.settings?.keep_in_history) : (latest.keep_in_history !== shownKeep ? latest.keep_in_history : readKeep);
        const text = colabNow !== shownColab
          ? "没有切换：Colab 接管状态刚变了，请重新选择"
          : keepNow !== shownKeep
            ? "没有切换：留图设置刚在别处改过，请按现在的状态重新选择"
            : "没有切换：状态刚更新，请重新选择";
        return { ok: false, changed: true, text };
      }
      const expected = source === "cloud"
        ? { provider_id: target.provider_id, model_id: target.model_id, expected_binding_scope: target.expected_binding_scope }
        : null;
      const next = await writeSettings({
        keep_in_history: Boolean(fresh.settings.keep_in_history) && fresh.dialog_llm?.vision_support !== "text_only",
        ...visionSourcePatch(source, { local_model: localModel }, localModels),
      }, expected ? { expected_slot_binding: expected } : null);
      apply(next);
      const lateText = await movedText(next, "已切到云端，但");
      if (lateText) return { ok: false, changed: true, text: lateText };
      return { ok: true, text: VISION_EFFECT_TEXT };
    } catch (e) {
      if (e?.code === "voice_binding_changed") {
        let after = null;
        try {
          after = await readStatus();
          if (after) apply(after);
        } catch {
          after = null;
        }
        const detail = after && target ? await bindingChangedText(after.registry_binding, target) : "";
        return { ok: false, changed: true, text: `没有切换：${detail || e.message || "这里的模型刚在别处改过"}，请重新选择` };
      }
      void refreshSilent();
      return { ok: false, text: `没切换成功：${e.message}` };
    }
  };

  return {
    effectiveBuiltinStatus, onBuiltinStatus, saved, config, cameras, loaded, ready, unavailable,
    dialog, resolvedTarget, registryBinding, colabOverride, localModels, runtime, busy, setBusy,
    testing, loadError, result, testResult, slotDraftDirty, dirty, groupDirty, savedSource,
    dialogSupport, dialogTextOnly, handleSlotDraftChange, refreshSilent, update, save, test,
    switchSource,
  };
}
