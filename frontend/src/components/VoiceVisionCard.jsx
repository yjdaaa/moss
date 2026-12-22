import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowDown, ArrowUp, Camera, FlaskConical, RefreshCw } from "lucide-react";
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
import { openKeyManagerDrawer } from "../aiRegistryStore.js";
import { InlineSlotConfigurator } from "./ai/InlineSlotConfigurator.jsx";
import { SaveBar, VoiceGroup, focusVoiceGroup, useVoiceSurfaceVisible } from "./VoiceLayout.jsx";
import { VoiceBinding } from "./voice-builtin/BuiltinModelGroup.jsx";
import { focusLocalModel } from "./voice-builtin/shared.js";

const defaults = {
  enabled: false,
  source: "auto",
  use_dialog_llm: false,
  keep_in_history: false,
  local_model: "",
};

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
  const [switchingToCloud, setSwitchingToCloud] = useState(false);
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
  const dirtyRef = useRef(groupDirty);
  dirtyRef.current = groupDirty;
  const busyRef = useRef(busy || testing);
  busyRef.current = busy || testing;
  const statusSignalRef = useRef(statusSignal);
  statusSignalRef.current = statusSignal;
  const lastSyncedSignalRef = useRef(statusSignal);
  const wasVisibleRef = useRef(surfaceVisible);
  const refreshInFlightRef = useRef(false);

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


  const apply = useCallback((state) => {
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
    setSaved(next);
    setConfig(next);
    setSavedCameras(nextCameras);
    setCameras(nextCameras);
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

  const refreshSilent = useCallback(async () => {
    if (refreshInFlightRef.current || busyRef.current) return;
    refreshInFlightRef.current = true;
    try {
      const state = await voiceApi.visionStatus();
      if (!mountedRef.current) return;
      setLoadError("");
      if (dirtyRef.current || busyRef.current) {
        applyReadOnly(state);
      } else {
        apply(state);
      }
    } catch {
      // 静默刷新不冲掉当前提示
    } finally {
      refreshInFlightRef.current = false;
    }
  }, [apply, applyReadOnly]);
  const refreshSilentRef = useRef(refreshSilent);
  refreshSilentRef.current = refreshSilent;

  useEffect(() => {
    mountedRef.current = true;
    voiceApi.visionStatus().then((state) => {
      if (!mountedRef.current) return;
      lastSyncedSignalRef.current = statusSignalRef.current;
      apply(state);
    }).catch((e) => {
      if (mountedRef.current) setLoadError(e.message);
    });
    return () => { mountedRef.current = false; };
  }, [apply]);

  // 卡片常驻：切回可见或 builtin 大模型 / Colab / 本地视觉模型安装态变化时静默刷新；有未保存草稿时只刷新只读状态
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
  // 本地视觉模型加载中时每 2 秒刷新一次运行状态（只更新状态，不覆盖正在编辑的表单；单飞 + 卸载清理 + 显式报错）
  useEffect(() => {
    if (runtime?.state !== "starting") return undefined;
    let alive = true;
    let inFlight = false;
    const timer = setInterval(() => {
      if (inFlight) return;
      inFlight = true;
      voiceApi.visionStatus().then((state) => {
        if (!alive) return;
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
  }, [runtime?.state]);
  const source = visionSource(config);
  const savedSource = visionSource(saved);
  useEffect(() => {
    if (source !== "cloud") setSlotDraftDirty(false);
  }, [source]);
  const dialogSupport = dialog.vision_support || "unknown";
  const dialogTextOnly = dialogSupport === "text_only";
  const localPicked = localModels.find((item) => item.id === config.local_model);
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

  const handleSourceSelectChange = (value) => {
    if (value === source) return;
    if (!(source === "cloud" && value !== "cloud" && slotDraftDirty)) {
      setConfig((current) => ({ ...current, ...visionSourcePatch(value, current, localModels) }));
      setResult(null);
      setTestResult(null);
      return;
    }
    void (async () => {
      const ok = await showConfirm(
        "云端视觉模型有尚未确认的选择，切换视觉来源会放弃该选择，确定继续吗？",
        {
          title: "放弃未确认的选择",
          tone: "warning",
          confirmText: "放弃并切换",
          cancelText: "留在这里",
          defaultFocus: "cancel",
        },
      );
      if (!ok || !mountedRef.current) return;
      setSlotDraftDirty(false);
      setConfig((current) => ({ ...current, ...visionSourcePatch(value, current, localModels) }));
      setResult(null);
      setTestResult(null);
    })();
  };

  const usbMissingSelectedDevice = config.enabled && cameras.usb_enabled && !String(cameras.usb_device_id || "").trim();
  const allowedDevicesError = voiceCameraAllowedDevicesError(cameras.allowed_devices);
  const blocked = usbMissingSelectedDevice ? "开启外置 USB 摄像头前，请先选定设备" : allowedDevicesError;

  const save = async () => {
    setBusy(true);
    setTestResult(null);
    try {
      const state = await voiceApi.visionSave({
        settings: {
          ...config,
          keep_in_history: !dialogTextOnly && config.keep_in_history,
          voice_cameras: voiceCamerasPayload(cameras),
        },
      });
      if (!mountedRef.current) return;
      apply(state);
      setResult({ ok: true, text: savedNoteText("视觉设置", "设备下次连接时生效") });
    } catch (e) {
      if (mountedRef.current) setResult({ ok: false, text: `保存失败：${e.message}` });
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
        voiceApi.visionStatus().then((state) => {
          if (mountedRef.current) applyReadOnly(state);
        }).catch((err) => {
          if (mountedRef.current) setLoadError(err.message);
        });
      }
    }
  };

  const autoLocalModel =
    localModels.find((item) => item.id === saved.local_model && item.installed) ||
    localModels.find((item) => item.installed) ||
    null;
  const cloudReady = voiceBindingReady(registryBinding);
  const cloudLabel = voiceBindingSummary(registryBinding);
  const autoResolved = (() => {
    const useBackendTarget =
      !dirty &&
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
          text: `当前对话模型（${resolvedTarget.model || dialog.model}）不支持看图，请在上方选择并配置专用本地或云端视觉模型。`,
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
        text: "自动模式：尚未配置专用视觉模型或对话大模型；请先配好多模态对话模型，或在此切换配置本地 / 云端视觉模型。",
      };
    }
    if (colabOverride.active) {
      return {
        tone: "ok",
        text: `自动模式：当前由 Colab T4（${colabOverride.model || "qwen3-vl-8b"}）接管看图。`,
      };
    }
    if (autoLocalModel) {
      return {
        tone: "ok",
        text: `自动模式：优先使用已下载的本地视觉模型「${autoLocalModel.label}」，照片不出电脑。`,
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
        text: `当前对话模型（${dialog.model}）不支持看图，请在上方选择并配置专用本地或云端视觉模型。`,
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
      text: "自动模式：尚未配置专用视觉模型或对话大模型；请先配好多模态对话模型，或在此切换配置本地 / 云端视觉模型。",
    };
  })();
  const savedLocalLabel = localModels.find((item) => item.id === saved.local_model)?.label || saved.local_model;
  const localAutoActive =
    savedSource === "auto"
    && (resolvedTarget?.kind === "local" || (!resolvedTarget?.kind && Boolean(autoLocalModel)));
  const dialogAutoActive = savedSource === "auto" && resolvedTarget?.kind === "dialog_llm";
  const cloudVisionSwitchDisabledReason = cloudReady
    ? ""
    : registryBinding?.binding_mode === "registry_ref" && registryBinding.reason
      ? `云端视觉模型暂不可用（${registryBinding.reason}），请先在下方修复后再切换`
      : "请先在下方选好并确认可用的云端视觉模型与密钥";

  const visionRuntimeOverride = useMemo(() => {
    if (colabOverride.active) {
      return {
        active: true,
        label: "Colab 临时接管",
        detail: colabOverride.model || "qwen3-vl-8b",
        canSwitchToCloud: false,
      };
    }
    if (!saved.enabled) return null;
    const otherBusy = (busy || testing) && !switchingToCloud;
    const switchDisabled = !cloudReady || otherBusy;
    const switchDisabledReason = !cloudReady
      ? cloudVisionSwitchDisabledReason
      : otherBusy
        ? "请等待当前操作完成后再切换"
        : "";
    if (savedSource === "local" || localAutoActive) {
      return {
        active: true,
        label: "本地视觉模型",
        detail:
          savedSource === "local"
            ? (savedLocalLabel || "")
            : (resolvedTarget?.label || resolvedTarget?.model || autoLocalModel?.label || ""),
        canSwitchToCloud: true,
        switchDisabled,
        switchDisabledReason,
        switching: switchingToCloud,
      };
    }
    if (savedSource === "dialog" || dialogAutoActive) {
      return {
        active: true,
        label: "当前对话模型",
        detail: resolvedTarget?.model || dialog.model || "",
        canSwitchToCloud: true,
        switchDisabled,
        switchDisabledReason,
        switching: switchingToCloud,
      };
    }
    return null;
  }, [
    colabOverride.active,
    colabOverride.model,
    saved.enabled,
    savedSource,
    localAutoActive,
    savedLocalLabel,
    resolvedTarget?.label,
    resolvedTarget?.model,
    autoLocalModel?.label,
    dialogAutoActive,
    dialog.model,
    cloudReady,
    cloudVisionSwitchDisabledReason,
    busy,
    testing,
    switchingToCloud,
  ]);

  const switchVisionToCloud = async () => {
    if (busy || testing || !cloudReady) return;
    const keepInHistoryDirty = config.keep_in_history !== saved.keep_in_history;
    setBusy(true);
    setSwitchingToCloud(true);
    setTestResult(null);
    setResult(null);
    try {
      const nextSettings = {
        ...saved,
        enabled: true,
        ...visionSourcePatch("cloud", saved, localModels),
        keep_in_history: !dialogTextOnly && saved.keep_in_history,
        voice_cameras: voiceCamerasPayload(savedCameras),
      };
      const state = await voiceApi.visionSave({ settings: nextSettings });
      if (!mountedRef.current) return;
      const raw = state.settings || {};
      const nextSaved = {
        enabled: Boolean(raw.enabled),
        source: state.source || raw.source || "auto",
        use_dialog_llm: Boolean(raw.use_dialog_llm),
        keep_in_history: Boolean(raw.keep_in_history),
        local_model: raw.local_model || "",
      };
      const nextSavedCameras = voiceCamerasForm(extractVoiceCamerasConfig(state));
      setSaved(nextSaved);
      setSavedCameras(nextSavedCameras);
      setConfig((current) => ({
        ...current,
        enabled: nextSaved.enabled,
        source: nextSaved.source,
        use_dialog_llm: nextSaved.use_dialog_llm,
        local_model: nextSaved.local_model,
        ...(keepInHistoryDirty ? {} : { keep_in_history: nextSaved.keep_in_history }),
      }));
      if (!camerasModified) {
        setCameras(nextSavedCameras);
      }
      applyReadOnly(state);
      loadedRef.current = true;
      setLoaded(true);
      setResult({ ok: true, text: savedNoteText("云端视觉路由", "设备下次连接时生效") });
    } catch (e) {
      if (mountedRef.current) setResult({ ok: false, text: `切换为云端视觉失败：${e.message}` });
    } finally {
      if (mountedRef.current) {
        setSwitchingToCloud(false);
        setBusy(false);
      }
    }
  };
  const autoSummaryTail = (() => {
    if (resolvedTarget?.kind === "local") return `自动 · 本地 ${resolvedTarget.label || resolvedTarget.model}`;
    if (resolvedTarget?.kind === "cloud") return `自动 · ${resolvedTarget.label || resolvedTarget.model}`;
    if (resolvedTarget?.kind === "dialog_llm") return `自动 · 继承 ${resolvedTarget.model}`;
    if (resolvedTarget?.kind === "dialog_text_only") return `自动 · ${resolvedTarget.model} 不支持看图`;
    if (autoLocalModel) return `自动 · 本地 ${autoLocalModel.label}`;
    if (cloudReady) return `自动 · ${cloudLabel}`;
    if (dialog.configured) return `自动 · 继承 ${dialog.model}`;
    return "自动 · 未就绪";
  })();
  const summary = loadError
    ? "读取失败"
    : !loaded
      ? "读取中…"
      : colabOverride.active
        ? `Colab T4 联动接管中 · ${colabOverride.model || "qwen3-vl-8b"}`
        : !saved.enabled
          ? "未开启"
          : savedSource === "auto"
            ? `已开启 · ${autoSummaryTail}`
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
      <VoiceBinding section="vision" binding={registryBinding} />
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
        <label className="voice-wide">
          <span>看图用哪个模型</span>
          <select
            className="text-input"
            value={source}
            disabled={busy || testing}
            onChange={(e) => void handleSourceSelectChange(e.target.value)}
            id="voice-vision-source"
          >
            <option value="auto">自动（优先专用视觉，未配时继承对话大模型）</option>
            <option value="local" disabled={!localModels.length}>本地视觉模型（断网可用，照片不出电脑）</option>
            <option value="cloud">云端专用模型 · {cloudLabel}</option>
            <option value="dialog">当前对话大模型（需支持看图）</option>
          </select>
        </label>
        {source === "cloud" && (
          <div className="voice-wide voice-inline-slot-wrap" id="voice-vision-cloud-config">
            <InlineSlotConfigurator
              slotId="voice_vision"
              compact
              onChanged={() => void refreshSilent()}
              onOpenKeyManager={() => openKeyManagerDrawer()}
              onDraftChange={handleSlotDraftChange}
              runtimeOverride={visionRuntimeOverride}
              onSwitchToCloud={visionRuntimeOverride?.canSwitchToCloud ? switchVisionToCloud : undefined}
            />
          </div>
        )}
        {source === "auto" && (
          <div
            className={`voice-hint voice-wide voice-hint--${autoResolved.tone}`}
            role={autoResolved.tone === "bad" ? "alert" : "status"}
            id="voice-vision-auto-resolved"
          >
            {autoResolved.text}
          </div>
        )}
        {source === "local" && (
          <>
            <label className="voice-wide">
              <span>本地视觉模型</span>
              <select className="text-input" value={config.local_model} disabled={busy || testing} onChange={(e) => update("local_model", e.target.value)} id="voice-vision-local-model">
                {localModels.map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.label}（{formatBytes(item.size)}{item.installed ? "" : "，未下载"}）
                  </option>
                ))}
              </select>
            </label>
            {localPicked && !localPicked.installed ? (
              <div className="voice-hint voice-hint--bad voice-wide voice-inline" role="status" id="voice-vision-local-missing">
                <span>{localPicked.label} 还没下载：先到“本地模型与磁盘”里下载，再回来保存。</span>
                <button type="button" className="voice-link-btn" onClick={() => focusLocalModel(localPicked.id, "voice-local-avail-fold")} id="voice-vision-local-goto">
                  去下载
                </button>
              </div>
            ) : (
              runtime && saved.local_model === config.local_model && saved.enabled && (
                <div className={`voice-hint voice-wide voice-hint--${runtime.state === "failed" ? "bad" : runtime.state === "ready" ? "ok" : ""}`} role="status" id="voice-vision-local-runtime">
                  {visionRuntimeText(runtime)}
                </div>
              )
            )}
          </>
        )}
        {source === "dialog" && (
          <div
            className={`voice-hint voice-wide voice-hint--${!dialog.configured || dialogTextOnly ? "bad" : "ok"}`}
            role={!dialog.configured || dialogTextOnly ? "alert" : "status"}
            id="voice-vision-dialog-status"
          >
            {!dialog.configured
              ? "还没有可用的对话模型：请先在“模型”里填好 OpenAI 兼容地址与模型名并保存密钥。"
              : dialogTextOnly
                ? `当前对话模型（${dialog.model}）不支持看图，请改用支持多模态的对话模型或在上方配置专用视觉模型。`
                : `照片会发给当前对话模型 ${dialog.model}（${dialog.url}）${dialogSupport === "supports" ? " · 已确认支持看图" : ""}。`}
          </div>
        )}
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
              : `后续追问会重发此图，需对话模型经测试确认支持看图后生效${source === "local" ? "" : "，会增加费用"}`}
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
          saved.enabled && source !== "cloud" && (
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
                    ? "请先确认或取消下方云端视觉模型选择"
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
