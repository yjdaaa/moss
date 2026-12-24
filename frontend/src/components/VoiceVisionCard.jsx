import React, { useCallback, useEffect, useRef, useState } from "react";
import { ArrowDown, ArrowUp, Camera, Check, Cpu, FlaskConical, MessageSquare, RefreshCw, Sparkles } from "lucide-react";
import { showConfirm } from "../appDialog.js";
import { VOICE_BUILTIN_STATUS_EVENT, voiceApi } from "../voiceApi.js";
import {
  VOICE_CAMERA_DEFAULT_OPTIONS,
  VOICE_CAMERA_SOURCE_LABELS,
  extractVoiceCameraStatus,
  extractVoiceCamerasConfig,
  formDirty,
  formatBytes,
  voiceBindingReady,
  voiceBindingSummary,
  moveVoiceCameraPriority,
  partitionExternalUsbDevices,
  savedNoteText,
  visionSource,
  visionSourcePatch,
  visionRuntimeText,
  voiceCameraAllowedDevicesError,
  voiceCameraLanStatusView,
  voiceCameraLastFrameText,
  voiceCameraPermissionView,
  voiceCamerasDirty,
  voiceCamerasForm,
  voiceCamerasPayload,
} from "../voiceState.js";
import { AI_REGISTRY_CHANGED_EVENT, openKeyManagerDrawer } from "../aiRegistryStore.js";
import { InlineSlotConfigurator } from "./ai/InlineSlotConfigurator.jsx";
import { SaveBar, VoiceGroup, focusVoiceGroup, useVoiceSurfaceVisible } from "./VoiceLayout.jsx";
import { focusLocalModel, voiceIdleReason } from "./voice-builtin/shared.js";
import { bindingChangedText } from "./voice-builtin/sourceSwitch.js";

const defaults = {
  enabled: false,
  source: "auto",
  use_dialog_llm: false,
  keep_in_history: false,
  local_model: "",
};

const VISION_IDLE_TEXT = "视觉理解没开启，开启并保存后才会用到";
const VISION_COLAB_LOCKED_TEXT = "Colab 临时接管中，关闭接管后再选，原配置都还在";

const defaultVoiceCameras = voiceCamerasForm();

function formatCameraTestPreview(outcome) {
  if (!outcome || typeof outcome !== "object") return null;
  const width = Number(outcome.width);
  const height = Number(outcome.height);
  const elapsedMs = Number(outcome.elapsed_ms ?? outcome.capture_ms);
  const dataUrl = typeof outcome.data_url === "string" && outcome.data_url.startsWith("data:image/") ? outcome.data_url : "";
  const dims = Number.isFinite(width) && width > 0 && Number.isFinite(height) && height > 0 ? `${width} × ${height}` : "";
  const elapsed = Number.isFinite(elapsedMs) && elapsedMs >= 0 ? `${Math.round(elapsedMs)} ms` : "";
  const deviceName = typeof outcome.device_name === "string" ? outcome.device_name.trim() : "";
  return {
    ok: true,
    dataUrl,
    dims,
    elapsed,
    deviceName,
    text: outcome.message || "试拍成功（仅本机预览，未发送给视觉模型）",
  };
}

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
  });
}

export default function VoiceVisionCard({ status: builtinStatus = null } = {}) {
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
  const statusSignal = visionBuiltinSignal(effectiveBuiltinStatus);
  const [saved, setSaved] = useState(defaults);
  const [config, setConfig] = useState(defaults);
  const [savedCameras, setSavedCameras] = useState(defaultVoiceCameras);
  const [cameras, setCameras] = useState(defaultVoiceCameras);
  const [lanStatus, setLanStatus] = useState(null);
  const [usbPermission, setUsbPermission] = useState("");
  const [lastHostFrame, setLastHostFrame] = useState(null);
  const [usbDevices, setUsbDevices] = useState([]);
  const [usbDevicesLoaded, setUsbDevicesLoaded] = useState(false);
  const [usbDevicesLoading, setUsbDevicesLoading] = useState(false);
  const [usbDevicesError, setUsbDevicesError] = useState("");
  const [lanTesting, setLanTesting] = useState(false);
  const [lanTestPreview, setLanTestPreview] = useState(null);
  const [usbTesting, setUsbTesting] = useState(false);
  const [usbTestPreview, setUsbTestPreview] = useState(null);
  const [loaded, setLoaded] = useState(false);
  const [ready, setReady] = useState(false);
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
  const camerasModified = loaded && voiceCamerasDirty(savedCameras, cameras);
  const dirty = loaded && (formDirty(saved, config) || camerasModified);
  const groupDirty = dirty || slotDraftDirty;
  const mountedRef = useRef(true);
  const loadedRef = useRef(false);
  const formRef = useRef(null);
  formRef.current = { saved, config, savedCameras, cameras };
  const statusSignalRef = useRef(statusSignal);
  statusSignalRef.current = statusSignal;
  const lastSyncedSignalRef = useRef(statusSignal);
  const wasVisibleRef = useRef(surfaceVisible);
  // 每次读取和写入都换一个号，回来时号已经变了的读取一律作废：隐私开关不能被旧响应改回去
  const statusEpochRef = useRef(0);
  // 最近一次写上页面的开关、Colab 和留图。切换开头的读取不进这个代次，靠它判断前提是不是真的变了。
  const appliedPremiseRef = useRef({ enabled: false, colab: false, keep_in_history: false });

  const handleSlotDraftChange = useCallback((draft) => {
    setSlotDraftDirty(Boolean(draft?.dirty));
  }, []);

  const applyReadOnly = useCallback((state) => {
    setReady(!!state.ready);
    setDialog(state.dialog_llm || { configured: false, url: "", model: "", vision_support: "unknown" });
    setResolvedTarget(state.resolved_target || null);
    setRegistryBinding(state.registry_binding || null);
    setColabOverride(state.colab_override || { active: false, url: "", model: "" });
    setLocalModels(Array.isArray(state.local_models) ? state.local_models : []);
    setRuntime(state.local_runtime || null);
    const camStatus = extractVoiceCameraStatus(state);
    if (camStatus.lanStatus !== null) setLanStatus(camStatus.lanStatus);
    if (camStatus.usbPermission) setUsbPermission(camStatus.usbPermission);
    setLastHostFrame(camStatus.lastHostFrame);
  }, []);

  /**
   * 用后端状态更新页面。看图来源点了就保存，始终跟随后端；
   * 开关、留图和摄像头是要点保存的草稿，`keepDrafts` 时保留还没保存的那几项。
   */
  const apply = useCallback((state, { keepDrafts = true } = {}) => {
    // Rust 的 settings 仍可能含迁移前的字段，表单只接收可保存项。
    const raw = state.settings || {};
    const next = {
      enabled: Boolean(raw.enabled),
      source: state.source || raw.source || "auto",
      use_dialog_llm: Boolean(raw.use_dialog_llm),
      keep_in_history: Boolean(raw.keep_in_history),
      local_model: raw.local_model || "",
    };
    const nextCameras = voiceCamerasForm(extractVoiceCamerasConfig(state));
    appliedPremiseRef.current = {
      enabled: Boolean(next.enabled),
      colab: Boolean(state.colab_override?.active),
      keep_in_history: Boolean(next.keep_in_history),
    };
    const form = formRef.current;
    const keep = keepDrafts && loadedRef.current;
    const draftOf = (field) => (keep && form.config[field] !== form.saved[field] ? form.config[field] : next[field]);
    setSaved(next);
    setConfig({ ...next, enabled: draftOf("enabled"), keep_in_history: draftOf("keep_in_history") });
    setSavedCameras(nextCameras);
    setCameras(keep && voiceCamerasDirty(form.savedCameras, form.cameras) ? form.cameras : nextCameras);
    applyReadOnly(state);
    loadedRef.current = true;
    setLoaded(true);
  }, [applyReadOnly]);

  const loadCameraDevices = useCallback(async ({ silent = false } = {}) => {
    setUsbDevicesLoading(true);
    if (!silent) setUsbDevicesError("");
    try {
      const res = await voiceApi.voiceCameraDevices();
      if (!mountedRef.current) return null;
      const list = Array.isArray(res?.devices) ? res.devices : [];
      setUsbDevices(list);
      setUsbDevicesLoaded(true);
      const listErr = typeof res?.error === "string" ? res.error.trim() : "";
      setUsbDevicesError(silent ? "" : listErr);
      if (typeof res?.permission === "string" && res.permission) {
        setUsbPermission(res.permission);
      }
      if (res?.lan_status && typeof res.lan_status === "object") {
        setLanStatus(res.lan_status);
      }
      return res;
    } catch (e) {
      if (!mountedRef.current) return null;
      if (!silent) setUsbDevicesError(e?.message || "读取外置 USB 摄像头列表失败");
      return null;
    } finally {
      if (mountedRef.current) setUsbDevicesLoading(false);
    }
  }, []);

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

  const updateCamera = (patch) => {
    setCameras((current) => ({ ...current, ...patch }));
    setResult(null);
  };

  const { external: externalUsbDevices, excluded: excludedUsbDevices } = partitionExternalUsbDevices(usbDevices);
  const selectedExternalUsb = externalUsbDevices.find((dev) => dev.id === cameras.usb_device_id) || null;
  const savedUsbMissing = Boolean(cameras.usb_device_id && usbDevicesLoaded && !selectedExternalUsb);
  const usbDisabledControl = busy || testing || !config.enabled;
  const lanStatusView = voiceCameraLanStatusView(lanStatus);
  const usbPermissionView = voiceCameraPermissionView(usbPermission);
  const lastHostFrameText = voiceCameraLastFrameText(lastHostFrame);

  const toggleLanEnabled = async (checked) => {
    if (checked && !cameras.lan_enabled) {
      const ok = await showConfirm(
        "开启后语音指令会按需向局域网摄像头拍 1 帧并交给当前视觉模型（仅内存，不存盘）。确认允许语音调用局域网摄像头吗？",
        { title: "允许语音调用局域网摄像头？", tone: "warning", confirmText: "允许开启" },
      );
      if (!ok || !mountedRef.current) return;
      void loadCameraDevices({ silent: true });
    }
    updateCamera({ lan_enabled: Boolean(checked) });
  };

  const toggleUsbEnabled = async (checked) => {
    if (checked && !cameras.usb_enabled) {
      const ok = await showConfirm(
        "仅允许你选定的外置 USB 摄像头，严禁调用电脑内置摄像头；语音绝不弹系统授权框，窗口藏进托盘时也可按需拍 1 帧后立即关灯。确认允许语音调用外置 USB 摄像头吗？",
        { title: "允许语音调用外置 USB 摄像头？", tone: "warning", confirmText: "允许开启" },
      );
      if (!ok || !mountedRef.current) return;
      void loadCameraDevices({ silent: true });
    }
    updateCamera({ usb_enabled: Boolean(checked) });
  };

  const handleSelectUsbDevice = (deviceId) => {
    const picked = externalUsbDevices.find((dev) => dev.id === deviceId) || null;
    setUsbTestPreview(null);
    updateCamera({
      usb_device_id: picked ? picked.id : "",
      usb_device_name: picked ? picked.name : "",
    });
  };

  const testLanCamera = async () => {
    if (lanTesting || busy) return;
    setLanTesting(true);
    setLanTestPreview(null);
    try {
      const outcome = await voiceApi.voiceCameraTest({ source: "lan" });
      if (!mountedRef.current) return;
      setLanTestPreview(formatCameraTestPreview(outcome));
      void loadCameraDevices({ silent: true });
    } catch (e) {
      if (mountedRef.current) {
        setLanTestPreview({ ok: false, text: e?.message || "局域网摄像头试拍失败" });
      }
    } finally {
      if (mountedRef.current) setLanTesting(false);
    }
  };

  const testUsbCamera = async () => {
    if (usbTesting || busy) return;
    setUsbTesting(true);
    setUsbTestPreview(null);
    try {
      if (usbPermission === "not_determined" || !usbPermission) {
        const permRes = await voiceApi.voiceCameraRequestPermission();
        if (!mountedRef.current) return;
        const nextPerm = typeof permRes?.permission === "string" ? permRes.permission : "";
        if (nextPerm) setUsbPermission(nextPerm);
        if (nextPerm && nextPerm !== "authorized") {
          const guide = voiceCameraPermissionView(nextPerm).guide;
          setUsbTestPreview({ ok: false, text: guide || "尚未获得系统摄像头权限，无法试拍。" });
          return;
        }
      }
      let targetId = cameras.usb_device_id;
      let targetName = cameras.usb_device_name;
      if (!targetId) {
        const devRes = await loadCameraDevices({ silent: false });
        if (!mountedRef.current) return;
        const refreshedExternal = partitionExternalUsbDevices(devRes?.devices).external;
        if (refreshedExternal.length === 1) {
          targetId = refreshedExternal[0].id;
          targetName = refreshedExternal[0].name;
          updateCamera({ usb_device_id: targetId, usb_device_name: targetName });
        }
      }
      if (!targetId) {
        setUsbTestPreview({ ok: false, text: "请先在上方下拉框选定一台外置 USB 摄像头（电脑内置与虚拟摄像头已排除）。" });
        return;
      }
      const outcome = await voiceApi.voiceCameraTest({ source: "usb", device_id: targetId });
      if (!mountedRef.current) return;
      setUsbTestPreview(formatCameraTestPreview(outcome));
      void loadCameraDevices({ silent: true });
    } catch (e) {
      if (mountedRef.current) {
        setUsbTestPreview({ ok: false, text: e?.message || "外置 USB 摄像头试拍失败" });
      }
    } finally {
      if (mountedRef.current) setUsbTesting(false);
    }
  };

  const usbMissingSelectedDevice = config.enabled && cameras.usb_enabled && !String(cameras.usb_device_id || "").trim();
  const allowedDevicesError = voiceCameraAllowedDevicesError(cameras.allowed_devices);
  const blocked = usbMissingSelectedDevice ? "开启外置 USB 摄像头前，请先选定设备" : allowedDevicesError;

  const save = async () => {
    setBusy(true);
    setTestResult(null);
    try {
      const state = await writeSettings({
        ...config,
        keep_in_history: !dialogTextOnly && config.keep_in_history,
        voice_cameras: voiceCamerasPayload(cameras),
      });
      if (!mountedRef.current) return;
      apply(state, { keepDrafts: false });
      setResult({ ok: true, text: savedNoteText("视觉设置", "设备下次连接时生效") });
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
  const autoResolved = (() => {
    const useBackendTarget =
      savedSource === "auto" &&
      saved.enabled &&
      resolvedTarget &&
      resolvedTarget.kind &&
      resolvedTarget.kind !== "disabled";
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
   * 切换看图来源，返回 `{ ok, text, changed? }`。以后端最新设置为准，只改来源，开关与摄像头设置原样保留；
   * 视觉开关、留图、Colab 接管或云端绑定和用户点击时看到的不一样，就不写入，让用户按新状态重选。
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
      const shownEnabled = Boolean(saved.enabled);
      const shownColab = Boolean(colabOverride.active);
      const shownKeep = Boolean(saved.keep_in_history);
      const latest = appliedPremiseRef.current;
      const readEnabled = Boolean(fresh?.settings?.enabled);
      const readColab = Boolean(fresh?.colab_override?.active);
      const readKeep = Boolean(fresh?.settings?.keep_in_history);
      if (latest.enabled !== shownEnabled || latest.colab !== shownColab || latest.keep_in_history !== shownKeep || readEnabled !== shownEnabled || readColab !== shownColab || readKeep !== shownKeep) {
        const state = await readStatus();
        if (state) apply(state);
        const enabledNow = state ? Boolean(state.settings?.enabled) : (latest.enabled !== shownEnabled ? latest.enabled : readEnabled);
        const colabNow = state ? Boolean(state.colab_override?.active) : (latest.colab !== shownColab ? latest.colab : readColab);
        const keepNow = state ? Boolean(state.settings?.keep_in_history) : (latest.keep_in_history !== shownKeep ? latest.keep_in_history : readKeep);
        const text = enabledNow !== shownEnabled
          ? `没有切换：视觉理解刚在别处${enabledNow ? "开启" : "关闭"}，请按现在的状态重新选择`
          : colabNow !== shownColab
            ? "没有切换：Colab 接管状态刚变了，请重新选择"
            : keepNow !== shownKeep
              ? "没有切换：留图设置刚在别处改过，请按现在的状态重新选择"
              : "没有切换：状态刚更新，请重新选择";
        return { ok: false, changed: true, text };
      }
      const enabled = readEnabled;
      const expected = source === "cloud"
        ? {
          provider_id: target.provider_id,
          model_id: target.model_id,
          expected_binding_scope: target.expected_binding_scope,
        }
        : null;
      const next = await writeSettings({
        enabled,
        keep_in_history: Boolean(fresh.settings.keep_in_history) && fresh.dialog_llm?.vision_support !== "text_only",
        ...visionSourcePatch(source, { local_model: localModel }, localModels),
      }, expected ? { expected_slot_binding: expected } : null);
      apply(next);
      // 写入和返回之间别的入口也可能改过：以返回的真实状态为准
      const lateText = await movedText(next, "已切到云端，但");
      if (lateText) return { ok: false, changed: true, text: lateText };
      return { ok: true, text: enabled ? "设备下次连接时生效" : VISION_IDLE_TEXT };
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

  const visionIdleReason = saved.enabled ? voiceIdleReason(effectiveBuiltinStatus) : VISION_IDLE_TEXT;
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
        impact: saved.enabled ? "设备下次连接时生效" : VISION_IDLE_TEXT,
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
        {localModels.map((item) => {
          const chosen = savedSource === "local" && saved.local_model === item.id;
          return (
            <div key={item.id} className={`voice-local-pick-row${chosen ? " is-selected" : ""}`} data-local-vision={item.id}>
              <button
                type="button"
                role="radio"
                aria-checked={chosen}
                className="voice-local-pick-btn"
                disabled={!item.installed || applying || colabOverride.active}
                onClick={() => {
                  if (!chosen) void applySource(() => switchToLocal("local", `本地视觉模型「${item.label}」`, item.id));
                }}
              >
                <span className="voice-local-pick-radio" aria-hidden="true"><Check size={10} strokeWidth={3} /></span>
                <span className="voice-local-pick-tx"><span className="voice-local-pick-name"><b>{item.label}</b></span></span>
              </button>
              <span className="mono voice-local-pick-size">{formatBytes(item.size)}</span>
              <span className="voice-local-pick-ops">
                {chosen ? <span className="voice-inuse-pill">{stateLabel}</span> : null}
                {item.installed ? (
                  chosen ? null : <span className="voice-muted">已安装</span>
                ) : (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    data-local-vision-goto={item.id}
                    onClick={() => focusLocalModel(item.id, "voice-local-avail-fold")}
                  >
                    去下载
                  </button>
                )}
              </span>
            </div>
          );
        })}
      </div>
      {runtime && saved.enabled && savedSource === "local" ? (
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
    sub: savedSource === "auto" ? `${saved.enabled ? "现在用" : "开启后用"} ${autoTargetName}` : "优先专用视觉模型，没配时用对话模型",
    active: savedSource === "auto" && !colabOverride.active,
    warn: savedSource === "auto" && saved.enabled && autoResolved.tone !== "ok",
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
        : !saved.enabled
          ? "未开启"
          : savedSource === "auto"
            ? `已开启 · 自动 · ${autoTargetName}`
            : savedSource === "dialog"
              ? `已开启 · 对话模型 ${dialog.model || "未配置"}`
              : savedSource === "local"
                ? `已开启 · 本地 ${savedLocalLabel}`
                : `已开启 · ${cloudLabel}`;
  return (
    <VoiceGroup
      id="vision"
      title="视觉理解"
      label="语音视觉模型"
      summary={summary}
      tone={colabOverride.active || saved.enabled ? "ok" : undefined}
      persistFold={false}
      dirty={groupDirty}
    >
      <p className="voice-muted">默认关闭。开启后允许小智拍照请模型解释，不会自动开摄像头，结果也不能控制机器；选云端或对话模型时会上传照片，选本地模型仅在本机处理。</p>
      {colabOverride.active && (
        <div className="voice-hint voice-hint--ok voice-inline" role="status" id="voice-vision-colab-override">
          <span>当前已开启「本地模型 › Colab T4 专属联动」，摄像头看图临时由 Colab 多模态模型（{colabOverride.model || "qwen3-vl-8b"}）接管；关闭该开关后立即恢复下方的视觉设置。</span>
          <button type="button" className="voice-link-btn" onClick={() => focusVoiceGroup("local-models", "voice-local-colab-bridge")}>
            去联动开关
          </button>
        </div>
      )}
      {loadError && <div className="voice-hint voice-hint--bad" role="alert">{loadError}</div>}
      <div className="voice-form-grid">
        <label className="voice-check voice-wide">
          <input type="checkbox" checked={config.enabled} disabled={busy || testing} onChange={(e) => update("enabled", e.target.checked)} id="voice-vision-enabled" />
          <span>启用视觉理解</span>
        </label>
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
            switchEpoch={`${Boolean(saved.enabled)}:${Boolean(saved.keep_in_history)}`}
            externalBusy={busy || testing || !loaded}
            onBusyChange={setBusy}
          />
        </div>
        <label className="voice-check voice-wide">
          <input
            type="checkbox"
            checked={!dialogTextOnly && config.keep_in_history}
            disabled={busy || testing || !config.enabled || dialogTextOnly}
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
      <div className="voice-block voice-camera-section" id="voice-vision-cameras">
        <div className="voice-block-h">
          <h3>语音可用的摄像头</h3>
          <span className="voice-muted">默认仅允许小智自带摄像头；开启主机镜头后按需单帧抓拍，纯内存不存盘</span>
        </div>
        {!config.enabled && (
          <div className="voice-hint" role="status" id="voice-vision-cameras-disabled-hint">
            请先开启上方视觉理解总开关
          </div>
        )}
        <div className={`voice-camera-body${!config.enabled ? " is-disabled" : ""}`}>
          <div className="voice-camera-card" id="voice-camera-lan-card">
            <div className="voice-camera-head">
              <label className="voice-check">
                <input
                  type="checkbox"
                  id="voice-camera-lan-enabled"
                  checked={cameras.lan_enabled}
                  disabled={usbDisabledControl}
                  onChange={(e) => void toggleLanEnabled(e.target.checked)}
                />
                <span>局域网摄像头（ESP32-CAM / 闲置手机）</span>
              </label>
              <span
                className={`ob-pill ob-pill--${lanStatusView.tone}`}
                id="voice-camera-lan-status"
              >
                {lanStatusView.text}
              </span>
            </div>
            {lanStatusView.detail && (
              <p className="voice-muted" id="voice-camera-lan-detail">{lanStatusView.detail}</p>
            )}
            <div className="voice-actions">
              <button
                type="button"
                className="btn btn-ghost"
                id="voice-camera-lan-test"
                disabled={usbDisabledControl || lanTesting}
                onClick={() => void testLanCamera()}
              >
                <Camera size={13} aria-hidden="true" /> {lanTesting ? "试拍中…" : "测试拍一张"}
              </button>
              <button
                type="button"
                className="btn btn-ghost"
                id="voice-camera-lan-refresh"
                disabled={usbDisabledControl || usbDevicesLoading}
                onClick={() => void loadCameraDevices({ silent: false })}
              >
                <RefreshCw size={13} className={usbDevicesLoading ? "voice-spin" : undefined} aria-hidden="true" /> 刷新状态
              </button>
            </div>
            {lanTestPreview && (
              lanTestPreview.ok ? (
                <div className="voice-camera-preview" role="status" id="voice-camera-lan-preview">
                  {lanTestPreview.dataUrl && (
                    <img
                      className="voice-camera-thumb"
                      src={lanTestPreview.dataUrl}
                      alt="局域网摄像头试拍预览"
                    />
                  )}
                  <div className="voice-camera-preview-meta">
                    <span className="voice-ok">{lanTestPreview.text}</span>
                    <span>{[lanTestPreview.dims, lanTestPreview.elapsed].filter(Boolean).join(" · ") || "本机预览完成"}</span>
                  </div>
                </div>
              ) : (
                <div className="voice-hint voice-hint--bad" role="alert" id="voice-camera-lan-preview">
                  {lanTestPreview.text}
                </div>
              )
            )}
          </div>

          <div className="voice-camera-card" id="voice-camera-usb-card">
            <div className="voice-camera-head">
              <label className="voice-check">
                <input
                  type="checkbox"
                  id="voice-camera-usb-enabled"
                  checked={cameras.usb_enabled}
                  disabled={usbDisabledControl}
                  onChange={(e) => void toggleUsbEnabled(e.target.checked)}
                />
                <span>外置 USB 摄像头（绝不调用电脑内置摄像头）</span>
              </label>
              {usbPermissionView.text && (
                <span
                  className={`ob-pill ob-pill--${usbPermissionView.tone}`}
                  id="voice-camera-usb-permission"
                >
                  {usbPermissionView.text}
                </span>
              )}
            </div>
            {usbPermissionView.guide && (
              <div
                className={`voice-hint voice-hint--${usbPermissionView.tone === "bad" ? "bad" : "warn"}`}
                role="status"
                id="voice-camera-usb-permission-guide"
              >
                {usbPermissionView.guide}
              </div>
            )}
            <div className="voice-form-grid">
              <div className="voice-field voice-wide">
                <div className="voice-field-head">
                  <label htmlFor="voice-camera-usb-select">选定外置 USB 摄像头</label>
                  <button
                    type="button"
                    className="voice-link-btn"
                    id="voice-camera-usb-refresh"
                    disabled={usbDisabledControl || usbDevicesLoading}
                    onClick={() => void loadCameraDevices({ silent: false })}
                  >
                    <RefreshCw size={12} className={usbDevicesLoading ? "voice-spin" : undefined} aria-hidden="true" />
                    {usbDevicesLoading ? "扫描中…" : usbDevicesLoaded ? "刷新设备" : "扫描外置 USB 设备"}
                  </button>
                </div>
                <select
                  className="text-input"
                  id="voice-camera-usb-select"
                  value={cameras.usb_device_id}
                  disabled={usbDisabledControl}
                  onChange={(e) => handleSelectUsbDevice(e.target.value)}
                >
                  <option value="">
                    {externalUsbDevices.length > 0
                      ? "请选择一台外置 USB 摄像头"
                      : usbDevicesLoaded
                        ? "未检测到外置 USB 摄像头"
                        : "请先点右侧「扫描外置 USB 设备」"}
                  </option>
                  {cameras.usb_device_id && !selectedExternalUsb && (
                    <option value={cameras.usb_device_id} disabled={savedUsbMissing}>
                      {cameras.usb_device_name || cameras.usb_device_id}
                      {savedUsbMissing ? "（当前未连接或非外置 USB）" : "（已保存）"}
                    </option>
                  )}
                  {externalUsbDevices.map((dev) => (
                    <option key={dev.id} value={dev.id}>
                      {dev.name}
                    </option>
                  ))}
                </select>
              </div>
            </div>
            {usbDevicesError && (
              <div className="voice-hint voice-hint--bad" role="alert" id="voice-camera-usb-error">
                {usbDevicesError}
              </div>
            )}
            {excludedUsbDevices.length > 0 && (
              <p className="voice-camera-excluded" id="voice-camera-usb-excluded">
                已自动排除内置 / 虚拟摄像头（不可选择）：
                {excludedUsbDevices.map((dev) => dev.name).join("、")}
              </p>
            )}
            <div className="voice-actions">
              <button
                type="button"
                className="btn btn-ghost"
                id="voice-camera-usb-test"
                disabled={usbDisabledControl || usbTesting}
                onClick={() => void testUsbCamera()}
              >
                <Camera size={13} aria-hidden="true" /> {usbTesting ? "授权并试拍中…" : "授权并测试拍一张"}
              </button>
              <span className="voice-muted">仅本机显式触发系统权限并预览 1 帧，不送视觉模型</span>
            </div>
            {usbTestPreview && (
              usbTestPreview.ok ? (
                <div className="voice-camera-preview" role="status" id="voice-camera-usb-preview">
                  {usbTestPreview.dataUrl && (
                    <img
                      className="voice-camera-thumb"
                      src={usbTestPreview.dataUrl}
                      alt="外置 USB 摄像头试拍预览"
                    />
                  )}
                  <div className="voice-camera-preview-meta">
                    <span className="voice-ok">{usbTestPreview.text}</span>
                    <span>
                      {[usbTestPreview.deviceName, usbTestPreview.dims, usbTestPreview.elapsed].filter(Boolean).join(" · ") || "本机预览完成"}
                    </span>
                  </div>
                </div>
              ) : (
                <div className="voice-hint voice-hint--bad" role="alert" id="voice-camera-usb-preview">
                  {usbTestPreview.text}
                </div>
              )
            )}
          </div>

          <div className="voice-camera-card" id="voice-camera-routing-card">
            <div className="voice-form-grid">
              <label className="voice-wide">
                <span>多个摄像头同时可用时的默认摄像头</span>
                <select
                  className="text-input"
                  id="voice-camera-default-source"
                  value={cameras.default_source}
                  disabled={usbDisabledControl}
                  onChange={(e) => updateCamera({ default_source: e.target.value })}
                >
                  {VOICE_CAMERA_DEFAULT_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </label>
              <label className="voice-check voice-wide">
                <input
                  type="checkbox"
                  id="voice-camera-auto-fallback"
                  checked={cameras.auto_fallback_unavailable}
                  disabled={usbDisabledControl}
                  onChange={(e) => updateCamera({ auto_fallback_unavailable: e.target.checked })}
                />
                <span>默认不可用时，按下面顺序自动选用其他可用镜头（会先口头说明）</span>
              </label>
              {cameras.auto_fallback_unavailable && (
                <div className="voice-field voice-wide" id="voice-camera-priority-order">
                  <span>备用镜头优先级顺序</span>
                  <ol className="voice-camera-priority-list">
                    {cameras.priority_order.map((srcKey, index) => (
                      <li key={srcKey} className="voice-camera-priority-item" data-source={srcKey}>
                        <span>{index + 1}. {VOICE_CAMERA_SOURCE_LABELS[srcKey] || srcKey}</span>
                        <span className="voice-camera-priority-actions">
                          <button
                            type="button"
                            className="btn btn-ghost voice-inline-btn"
                            id={`voice-camera-priority-up-${srcKey}`}
                            aria-label={`上移 ${VOICE_CAMERA_SOURCE_LABELS[srcKey] || srcKey}`}
                            disabled={usbDisabledControl || index === 0}
                            onClick={() => updateCamera({ priority_order: moveVoiceCameraPriority(cameras.priority_order, index, -1) })}
                          >
                            <ArrowUp size={12} aria-hidden="true" /> 上移
                          </button>
                          <button
                            type="button"
                            className="btn btn-ghost voice-inline-btn"
                            id={`voice-camera-priority-down-${srcKey}`}
                            aria-label={`下移 ${VOICE_CAMERA_SOURCE_LABELS[srcKey] || srcKey}`}
                            disabled={usbDisabledControl || index === cameras.priority_order.length - 1}
                            onClick={() => updateCamera({ priority_order: moveVoiceCameraPriority(cameras.priority_order, index, 1) })}
                          >
                            <ArrowDown size={12} aria-hidden="true" /> 下移
                          </button>
                        </span>
                      </li>
                    ))}
                  </ol>
                </div>
              )}
              <label className="voice-wide">
                <span>允许调用主机摄像头的小智设备（留空表示所有已允许的小智，多个设备 ID 用逗号分隔）</span>
                <input
                  type="text"
                  className="text-input mono"
                  id="voice-camera-allowed-devices"
                  value={cameras.allowed_devices}
                  disabled={usbDisabledControl}
                  placeholder="留空表示全部已允许设备，如：aa:bb:cc:11:22:33, dd:ee:ff:44:55:66"
                  onChange={(e) => updateCamera({ allowed_devices: e.target.value })}
                />
              </label>
              {allowedDevicesError && (
                <div className="voice-hint voice-hint--bad voice-wide" role="alert" id="voice-camera-allowed-devices-error">
                  {allowedDevicesError}
                </div>
              )}
            </div>
            {lastHostFrameText && (
              <p className="voice-muted" id="voice-camera-last-frame">
                {lastHostFrameText}
              </p>
            )}
          </div>
        </div>
      </div>
      {testResult && <div className={`voice-hint voice-hint--${testResult.ok ? "ok" : "bad"}`} role={testResult.ok ? "status" : "alert"}>{testResult.text}</div>}
      <SaveBar
        id="voice-vision-save"
        target="视觉设置"
        dirty={dirty}
        busy={busy || testing}
        saving={busy}
        blocked={blocked}
        result={result}
        onSave={() => void save()}
        extra={
          saved.enabled && savedSource !== "cloud" && (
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
