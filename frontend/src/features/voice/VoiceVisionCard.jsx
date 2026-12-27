import React, { useCallback, useEffect, useRef, useState } from "react";
import { ArrowUpRight, Check, Cpu, Download, FlaskConical, MessageSquare, Sparkles } from "lucide-react";
import { VOICE_BUILTIN_STATUS_EVENT, voiceApi } from "../../shared/voice/voiceApi.js";
import {
  VOICE_CAMERA_SOURCE_LABELS,
  extractVoiceCamerasConfig,
  formDirty,
  formatBytes,
  localModelView,
  voiceBindingReady,
  voiceBindingSummary,
  savedNoteText,
  visionSource,
  visionSourcePatch,
  visionRuntimeText,
  voiceCamerasForm,
  voiceUsbBound,
} from "../../shared/voice/voiceState.js";
import { AI_REGISTRY_CHANGED_EVENT, openKeyManagerDrawer } from "../../shared/ai/aiRegistryStore.js";
import { InlineSlotConfigurator } from "../../components/ai/InlineSlotConfigurator.jsx";
import { SaveBar, VoiceGroup, focusVoiceGroup, useVoiceSurfaceVisible } from "../../components/VoiceLayout.jsx";
import { DownloadProgress, EnableStoppedNote, downloadAndEnable, liveModel, waitingEnable } from "./builtin/enableAfterDownload.jsx";
import { voiceIdleReason } from "./builtin/shared.js";
import { bindingChangedText } from "./builtin/sourceSwitch.js";

const defaults = {
  source: "auto",
  use_dialog_llm: false,
  keep_in_history: false,
  local_model: "",
};

const VISION_EFFECT_TEXT = "下次看图时生效";
const VISION_TOOL_OFF_TEXT = "看图工具已关闭，重新勾选后才会用到";
const VISION_COLAB_LOCKED_TEXT = "Colab 临时接管中，关闭接管后再选，原配置都还在";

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
    // 下完自动启用是后端改的来源，等待结束就要重读
    enabling: builtinStatus.local?.enable_after_download?.vision,
  });
}

export default function VoiceVisionCard({ status: builtinStatus = null, onNavigate = null, onStatus = null } = {}) {
  const surfaceVisible = useVoiceSurfaceVisible();
  const [eventBuiltinStatus, setEventBuiltinStatus] = useState(null);
  useEffect(() => {
    if (builtinStatus) return undefined;
    const onStatus = (event) => {
      if (event?.detail?.status) setEventBuiltinStatus(event.detail.status);
    };
    window.addEventListener(VOICE_BUILTIN_STATUS_EVENT, onStatus);
    return () => window.removeEventListener(VOICE_BUILTIN_STATUS_EVENT, onStatus);
  }, [builtinStatus]);
  const effectiveBuiltinStatus = builtinStatus || eventBuiltinStatus;
  const onBuiltinStatus = onStatus || setEventBuiltinStatus;
  const statusSignal = visionBuiltinSignal(effectiveBuiltinStatus);
  const [saved, setSaved] = useState(defaults);
  const [config, setConfig] = useState(defaults);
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
  // 每次读取和写入都换一个号，回来时号已经变了的读取一律作废：刚保存的留图不能被旧响应改回去
  const statusEpochRef = useRef(0);
  // 最近一次写上页面的 Colab 和留图。切换开头的读取不进这个代次，靠它判断前提是不是真的变了。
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

  /**
   * 用后端状态更新页面。看图来源点了就保存，始终跟随后端；
   * 留图是要点保存的草稿，`keepDrafts` 时保留还没保存的改动。
   */
  const apply = useCallback((state, { keepDrafts = true } = {}) => {
    // Rust 的 settings 仍可能含迁移前的字段，表单只接收可保存项。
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

  /** 读后端状态；读的途中又有新的读取或写入（或卡片已卸载）就返回 null，不能拿来更新页面。 */
  const readStatus = useCallback(async () => {
    const epoch = ++statusEpochRef.current;
    const state = await voiceApi.visionStatus();
    return mountedRef.current && epoch === statusEpochRef.current ? state : null;
  }, []);
  /** 保存视觉设置；开始和结束都作废在途的读取，写入途中读到的可能还是旧值。`extra` 与 settings 平级，只在切换来源时带核对字段。 */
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

  // 卡片常驻：切回可见或 builtin 大模型 / Colab / 本地视觉模型安装态变化时静默刷新；未保存的草稿保留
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
      if (!document.hidden && loadedRef.current) {
        void refreshSilentRef.current();
      }
    };
    const canListenDoc = typeof document !== "undefined" && typeof document.addEventListener === "function";
    if (canListenDoc) document.addEventListener("visibilitychange", onVisibility);
    return () => {
      if (canListenDoc) document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [surfaceVisible, statusSignal]);
  // 账本变更立刻重读视觉状态。隐藏、收起或卸掉时不发；连着来的变更合并成一次补拉。
  useEffect(() => {
    if (!surfaceVisible) return undefined;
    const onRegistry = () => {
      refreshFromRegistry();
    };
    const canListen = typeof window !== "undefined" && typeof window.addEventListener === "function";
    if (canListen) window.addEventListener(AI_REGISTRY_CHANGED_EVENT, onRegistry);
    return () => {
      if (canListen) window.removeEventListener(AI_REGISTRY_CHANGED_EVENT, onRegistry);
    };
  }, [surfaceVisible, refreshFromRegistry]);
  // 本地视觉模型加载中时每 2 秒刷新一次运行状态（只更新状态，不覆盖正在编辑的表单；单飞 + 卸载清理 + 显式报错）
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
        // 失败也可能更新对话模型的看图能力。
        readStatus().then((state) => {
          if (state) applyReadOnly(state);
        }).catch((err) => {
          if (mountedRef.current) setLoadError(err.message);
        });
      }
    }
  };

  const usableLocal =
    localModels.find((item) => item.id === saved.local_model && item.installed) ||
    localModels.find((item) => item.installed) ||
    null;
  const cloudReady = voiceBindingReady(registryBinding);
  const cloudLabel = voiceBindingSummary(registryBinding);
  const toolOff = resolvedTarget?.kind === "disabled";
  const autoResolved = (() => {
    const useBackendTarget = savedSource === "auto" && Boolean(resolvedTarget?.kind) && !toolOff;
    if (useBackendTarget) {
      if (resolvedTarget.kind === "colab") {
        return {
          tone: "ok",
          text: `自动模式：当前由 Colab T4（${resolvedTarget.model || colabOverride.model || "qwen3-vl-8b"}）接管看图。`,
        };
      }
      if (resolvedTarget.kind === "local") {
        return {
          tone: "ok",
          text: `自动模式：优先使用已下载的本地视觉模型「${resolvedTarget.label || resolvedTarget.model}」，照片不出电脑。`,
        };
      }
      if (resolvedTarget.kind === "cloud") {
        return {
          tone: "ok",
          text: `自动模式：优先使用已配置的专用云端视觉模型（${resolvedTarget.label || resolvedTarget.model}）。`,
        };
      }
      if (resolvedTarget.kind === "dialog_text_only") {
        return {
          tone: "bad",
          text: `当前对话模型（${resolvedTarget.model || dialog.model}）不支持看图，请返回列表改选本地或云端视觉模型。`,
        };
      }
      if (resolvedTarget.kind === "dialog_llm") {
        const support = resolvedTarget.vision_support || dialogSupport;
        const probeHint =
          support === "supports"
            ? "已确认支持看图"
            : "测试或首次看图时将自动探测是否支持图片";
        return {
          tone: "ok",
          text: `自动模式：未配置专用视觉模型，将自动继承当前对话大模型（${resolvedTarget.model || dialog.model}，${probeHint}）。`,
        };
      }
      return {
        tone: "warn",
        text: "自动模式：尚未配置专用视觉模型或对话大模型；请先配好多模态对话模型，或返回列表选本地 / 云端视觉模型。",
      };
    }
    if (colabOverride.active) {
      return {
        tone: "ok",
        text: `自动模式：当前由 Colab T4（${colabOverride.model || "qwen3-vl-8b"}）接管看图。`,
      };
    }
    if (usableLocal) {
      return {
        tone: "ok",
        text: `自动模式：优先使用已下载的本地视觉模型「${usableLocal.label}」，照片不出电脑。`,
      };
    }
    if (cloudReady) {
      const label = cloudLabel;
      return {
        tone: "ok",
        text: `自动模式：优先使用已配置的专用云端视觉模型（${label}）。`,
      };
    }
    if (dialog.configured && dialogTextOnly) {
      return {
        tone: "bad",
        text: `当前对话模型（${dialog.model}）不支持看图，请返回列表改选本地或云端视觉模型。`,
      };
    }
    if (dialog.configured) {
      const probeHint =
        dialogSupport === "supports"
          ? "已确认支持看图"
          : "测试或首次看图时将自动探测是否支持图片";
      return {
        tone: "ok",
        text: `自动模式：未配置专用视觉模型，将自动继承当前对话大模型（${dialog.model}，${probeHint}）。`,
      };
    }
    return {
      tone: "warn",
      text: "自动模式：尚未配置专用视觉模型或对话大模型；请先配好多模态对话模型，或返回列表选本地 / 云端视觉模型。",
    };
  })();
  const savedLocalLabel = localModels.find((item) => item.id === saved.local_model)?.label || saved.local_model;
  const autoTargetName = (() => {
    if (resolvedTarget?.kind === "local") return `本地 ${resolvedTarget.label || resolvedTarget.model}`;
    if (resolvedTarget?.kind === "cloud") return `${resolvedTarget.label || resolvedTarget.model}`;
    if (resolvedTarget?.kind === "dialog_llm") return `继承 ${resolvedTarget.model}`;
    if (resolvedTarget?.kind === "dialog_text_only") return `${resolvedTarget.model} 不支持看图`;
    if (usableLocal) return `本地 ${usableLocal.label}`;
    if (cloudReady) return `${cloudLabel}`;
    if (dialog.configured) return `继承 ${dialog.model}`;
    return "未就绪";
  })();
  /**
   * 切换看图来源，返回 `{ ok, text, changed? }`。以后端最新设置为准，只改来源，留图与摄像头设置原样保留；
   * 留图、Colab 接管或云端绑定和用户点击时看到的不一样，就不写入，让用户按新状态重选。
   */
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
      // 只用来组装要写的设置：不进页面代次，也不直接铺到页面上。自动刷新不会把这一次作废。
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
        ? {
          provider_id: target.provider_id,
          model_id: target.model_id,
          expected_binding_scope: target.expected_binding_scope,
        }
        : null;
      const next = await writeSettings({
        keep_in_history: Boolean(fresh.settings.keep_in_history) && fresh.dialog_llm?.vision_support !== "text_only",
        ...visionSourcePatch(source, { local_model: localModel }, localModels),
      }, expected ? { expected_slot_binding: expected } : null);
      apply(next);
      // 写入和返回之间别的入口也可能改过：以返回的真实状态为准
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
        const detail = after && target
          ? await bindingChangedText(after.registry_binding, target)
          : "";
        return {
          ok: false,
          changed: true,
          text: `没有切换：${detail || e.message || "这里的模型刚在别处改过"}，请重新选择`,
        };
      }
      void refreshSilent();
      return { ok: false, text: `没切换成功：${e.message}` };
    }
  };
  const switchToCloud = (target) => switchSource("cloud", { target });
  const switchToLocal = async (source, name, localModel) => {
    const outcome = await switchSource(source, { localModel });
    return outcome.ok ? { ok: true, text: `已换成${name} · ${outcome.text}` } : outcome;
  };

  const visionIdleReason = toolOff ? VISION_TOOL_OFF_TEXT : voiceIdleReason(effectiveBuiltinStatus);
  const now = visionIdleReason ? "当前选的是" : "当前实际用";
  const visionRuntimeOverride = colabOverride.active
    ? {
      active: true,
      text: `当前实际用 Colab 临时接管（${colabOverride.model || "qwen3-vl-8b"}）`,
      canSwitchToCloud: false,
      lockedReason: "关闭 Colab 接管后才会用到这里选的模型",
    }
    : savedSource === "cloud"
      ? null
      : {
        active: true,
        text: savedSource === "local"
          ? `${now}本地视觉模型（${savedLocalLabel || "未下载"}）`
          : savedSource === "dialog"
            ? `${now}对话模型（${dialog.model || "未配置"}）`
            : `由「自动」决定用哪个（${autoTargetName}）`,
        canSwitchToCloud: true,
        impact: VISION_EFFECT_TEXT,
      };

  /** 自动与对话模型的详情：一段说明加一个选用按钮。 */
  const renderPlainSource = (id, tone, text, source) => ({ applySource, busy: applying }) => (
    <div className="voice-stack">
      <div className={`voice-hint voice-hint--${tone}`} role={tone === "bad" ? "alert" : "status"} id={id}>{text}</div>
      {!source.active && !source.disabledReason ? (
        <div className="voice-actions">
          <button type="button" className="btn btn-primary btn-sm" disabled={applying} onClick={() => void applySource(source.onUse)}>
            使用{source.name}
          </button>
        </div>
      ) : null}
    </div>
  );

  const renderLocalVision = ({ applySource, busy: applying, stateLabel }) => (
    <div className="voice-stack" id="voice-vision-local-pane">
      <div className="voice-local-pick-list" role="radiogroup" aria-label="本地视觉模型">
        {localModels.map((model) => {
          const item = { ...model, ...liveModel(effectiveBuiltinStatus, model.id) };
          const chosen = savedSource === "local" && saved.local_model === item.id;
          const usable = item.installed && !item.runtime_missing;
          const downloading = localModelView(item).canCancel;
          const waiting = waitingEnable(effectiveBuiltinStatus, "vision")?.model_id === item.id;
          const locked = applying || colabOverride.active;
          const enableLater = () => void downloadAndEnable({ model: item, setStatus: onBuiltinStatus });
          return (
            <div key={item.id} className={`voice-local-pick-row${chosen ? " is-selected" : ""}`} data-local-vision={item.id}>
              <button
                type="button"
                role="radio"
                aria-checked={chosen}
                className="voice-local-pick-btn"
                disabled={locked || (!usable && waiting)}
                onClick={() => {
                  if (!usable) enableLater();
                  else if (!chosen) void applySource(() => switchToLocal("local", `本地视觉模型「${item.label}」`, item.id));
                }}
              >
                <span className="voice-local-pick-radio" aria-hidden="true"><Check size={10} strokeWidth={3} /></span>
                <span className="voice-local-pick-tx"><span className="voice-local-pick-name"><b>{item.label}</b></span></span>
              </button>
              <span className="mono voice-local-pick-size">{formatBytes(item.size)}</span>
              <span className="voice-local-pick-ops">
                {chosen ? <span className="voice-inuse-pill">{stateLabel}</span> : null}
                {downloading ? (
                  <DownloadProgress status={effectiveBuiltinStatus} model={item} setStatus={onBuiltinStatus} />
                ) : usable ? (
                  chosen ? null : <span className="voice-muted">已安装</span>
                ) : (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    data-local-vision-enable={item.id}
                    disabled={locked}
                    onClick={enableLater}
                  >
                    <Download size={12} aria-hidden="true" /> 下载并启用
                  </button>
                )}
              </span>
            </div>
          );
        })}
      </div>
      {runtime && savedSource === "local" ? (
        <div className={`voice-hint voice-hint--${runtime.state === "failed" ? "bad" : runtime.state === "ready" ? "ok" : ""}`} role="status" id="voice-vision-local-runtime">
          {visionRuntimeText(runtime)}
        </div>
      ) : null}
    </div>
  );

  const localMissing = savedSource === "local" && !localModels.some((item) => item.id === saved.local_model && item.installed);
  const disabledReason = colabOverride.active ? VISION_COLAB_LOCKED_TEXT : "";
  const autoSource = {
    id: "auto",
    name: "自动选择",
    Icon: Sparkles,
    sub: savedSource === "auto" ? `现在用 ${autoTargetName}` : "优先专用视觉模型，没配时用对话模型",
    active: savedSource === "auto" && !colabOverride.active,
    warn: savedSource === "auto" && autoResolved.tone !== "ok",
    problem: autoResolved.tone === "ok" ? "" : "未就绪",
    disabledReason,
    onUse: () => switchToLocal("auto", "自动选择"),
  };
  const dialogProblem = !dialog.configured ? "未配置" : dialogTextOnly ? "不支持看图" : "";
  const dialogSource = {
    id: "dialog",
    name: "当前对话大模型",
    Icon: MessageSquare,
    sub: [dialog.model, dialogProblem || (dialogSupport === "supports" ? "支持看图" : "首次看图时确认是否支持")].filter(Boolean).join(" · "),
    active: savedSource === "dialog" && !colabOverride.active,
    warn: savedSource === "dialog" && Boolean(dialogProblem),
    problem: dialogProblem,
    disabledReason: disabledReason || (dialogProblem ? `对话模型${dialogProblem}` : ""),
    onUse: () => switchToLocal("dialog", "当前对话大模型"),
  };
  const visionLocalSources = [
    { ...autoSource, renderDetail: renderPlainSource("voice-vision-auto-resolved", autoResolved.tone, autoResolved.text, autoSource) },
    {
      id: "local",
      name: "本地视觉模型",
      Icon: Cpu,
      sub: [
        savedSource === "local" ? savedLocalLabel : usableLocal?.label,
        `已装 ${localModels.filter((item) => item.installed).length} 个`,
        "照片不出电脑",
      ].filter(Boolean).join(" · "),
      active: savedSource === "local" && !colabOverride.active,
      warn: localMissing || (savedSource === "local" && runtime?.state === "failed"),
      problem: localMissing ? "未下载" : runtime?.state === "failed" ? "启动失败" : "",
      disabledReason,
      // 一个都没下载时没有 onUse：点选用直接进详情去下载
      onUse: usableLocal ? () => switchToLocal("local", `本地视觉模型「${usableLocal.label}」`, usableLocal.id) : undefined,
      renderDetail: renderLocalVision,
    },
    {
      ...dialogSource,
      renderDetail: renderPlainSource(
        "voice-vision-dialog-status",
        dialogProblem ? "bad" : "ok",
        !dialog.configured
          ? "还没有可用的对话模型：请先在「大模型」里选好供应商和模型。"
          : dialogTextOnly
            ? `当前对话模型（${dialog.model}）不支持看图，请改用支持多模态的对话模型，或返回列表选专用视觉模型。`
            : `照片会发给当前对话模型 ${dialog.model}（${dialog.url}）${dialogSupport === "supports" ? " · 已确认支持看图" : ""}。`,
        dialogSource,
      ),
    },
  ];
  const summary = loadError
    ? "读取失败"
    : !loaded
      ? "读取中…"
      : colabOverride.active
        ? `Colab T4 联动接管中 · ${colabOverride.model || "qwen3-vl-8b"}`
        : toolOff
          ? "看图工具已关闭"
          : savedSource === "auto"
            ? `自动 · ${autoTargetName}`
            : `${savedSource === "dialog" ? `对话模型 ${dialog.model || "未配置"}` : savedSource === "local" ? `本地 ${savedLocalLabel}` : cloudLabel}${ready ? "" : " · 未就绪"}`;
  return (
    <VoiceGroup
      id="vision"
      title="视觉理解"
      label="语音视觉模型"
      summary={summary}
      tone={!loaded ? undefined : ready ? "ok" : "warn"}
      persistFold={false}
      dirty={groupDirty}
    >
      <p className="voice-muted">你让小智看东西时，它才拍一张交给看图模型，不会自己开摄像头，结果也不能控制机器。选云端或对话模型会上传照片，选本地模型只在本机处理。不想让小智看图，在「MOSS 内置工具」里取消「多源语音看图」。</p>
      {colabOverride.active && (
        <div className="voice-hint voice-hint--ok voice-inline" role="status" id="voice-vision-colab-override">
          <span>当前已开启「本地模型 › Colab T4 专属联动」，摄像头看图临时由 Colab 多模态模型（{colabOverride.model || "qwen3-vl-8b"}）接管；关闭该开关后立即恢复下方的视觉设置。</span>
          <button type="button" className="voice-link-btn" onClick={() => focusVoiceGroup("local-models", "voice-local-colab-bridge")}>
            去联动开关
          </button>
        </div>
      )}
      {loadError && <div className="voice-hint voice-hint--bad" role="alert">{loadError}</div>}
      {unavailable && <div className="voice-hint voice-hint--warn" role="status" id="voice-vision-unavailable">{unavailable}</div>}
      <EnableStoppedNote status={effectiveBuiltinStatus} kind="vision" />
      <div className="voice-form-grid">
        <div className="voice-wide voice-inline-slot-wrap">
          <InlineSlotConfigurator
            slotId="voice_vision"
            compact
            localSources={visionLocalSources}
            onChanged={() => void refreshSilent()}
            onOpenKeyManager={() => openKeyManagerDrawer()}
            onDraftChange={handleSlotDraftChange}
            runtimeOverride={visionRuntimeOverride}
            onSwitchToCloud={switchToCloud}
            idleReason={visionIdleReason}
            runtimeBinding={registryBinding}
            runtimeSync={effectiveBuiltinStatus?.voice_sync}
            switchEpoch={String(saved.keep_in_history)}
            externalBusy={busy || testing || !loaded}
            onBusyChange={setBusy}
          />
        </div>
        <label className="voice-check voice-wide">
          <input
            type="checkbox"
            checked={!dialogTextOnly && config.keep_in_history}
            disabled={busy || testing || dialogTextOnly}
            onChange={(e) => update("keep_in_history", e.target.checked)}
            id="voice-vision-keep-image"
          />
          <span>
            把照片留在对话上下文里（
            {dialogTextOnly
              ? "当前对话模型不支持看图，已禁用"
              : `后续追问会重发此图，需对话模型经测试确认支持看图后生效${savedSource === "local" ? "" : "，会增加费用"}`}
            ）
          </span>
        </label>
      </div>
      {cameras && (
        <p className="voice-muted" id="voice-vision-cameras">
          小智可用的摄像头：{["xiaozhi", ...(cameras.lan_enabled ? ["lan"] : []), ...(voiceUsbBound(cameras) ? ["usb"] : [])].map((key) => VOICE_CAMERA_SOURCE_LABELS[key]).join("、")}
          {onNavigate && (
            <button type="button" className="voice-link-btn" id="voice-vision-goto-camera" onClick={() => onNavigate("/camera")}>
              去摄像头页设置 <ArrowUpRight size={12} aria-hidden="true" />
            </button>
          )}
        </p>
      )}
      {testResult && <div className={`voice-hint voice-hint--${testResult.ok ? "ok" : "bad"}`} role={testResult.ok ? "status" : "alert"}>{testResult.text}</div>}
      <SaveBar
        id="voice-vision-save"
        target="视觉设置"
        dirty={dirty}
        busy={busy || testing}
        saving={busy}
        result={result}
        onSave={() => void save()}
        extra={
          savedSource !== "cloud" && (
            <button
              type="button"
              className="btn btn-ghost"
              id="voice-vision-test"
              disabled={groupDirty || busy || testing || !ready}
              onClick={test}
              title={
                dirty
                  ? "请先保存视觉设置"
                  : slotDraftDirty
                    ? "请先确认或取消上方的云端视觉模型选择"
                    : "只发送程序生成的小图，不调用摄像头"
              }
            >
              <FlaskConical size={13} /> {testing ? "测试中…" : "测试当前模型"}
            </button>
          )
        }
      />
    </VoiceGroup>
  );
}
