import React, { useCallback, useEffect, useRef, useState } from "react";
import { ArrowDown, ArrowUp, Camera, FlaskConical, Plus, RefreshCw, Trash2 } from "lucide-react";
import { showConfirm } from "../appDialog.js";
import { VOICE_BUILTIN_STATUS_EVENT, voiceApi } from "../voiceApi.js";
import {
  CLOUD_VENDOR_PRESETS,
  VOICE_CAMERA_DEFAULT_OPTIONS,
  VOICE_CAMERA_SOURCE_LABELS,
  activeVendorPresetId,
  cleanUrlInput,
  extractVoiceCameraStatus,
  extractVoiceCamerasConfig,
  formDirty,
  formatBytes,
  formatCloudProfileLabel,
  generateProfileId,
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
import { SaveBar, VoiceGroup, focusVoiceGroup, useVoiceSurfaceVisible } from "./VoiceLayout.jsx";
import { requestAiRegistryGoto } from "../aiRegistryFocus.js";
import { AdvancedFold } from "./voice-builtin/AdvancedFold.jsx";

const defaults = {
  enabled: false,
  source: "auto",
  url: "",
  model: "",
  use_dialog_llm: false,
  keep_in_history: false,
  local_model: "",
  active_profile: "",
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
  const llm = builtinStatus.models?.llm || {};
  const colab = builtinStatus.local?.colab || {};
  const localModels = Array.isArray(builtinStatus.local?.models)
    ? builtinStatus.local.models.map((item) => `${item?.id || ""}:${Boolean(item?.installed)}:${item?.state || ""}`).join("|")
    : "";
  return JSON.stringify({
    llm: [llm.active_id || "", llm.url || "", llm.model || "", Boolean(llm.configured), Boolean(llm.key_set)],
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
  const [profiles, setProfiles] = useState([]);
  const [editingId, setEditingId] = useState("default");
  const [creatingNew, setCreatingNew] = useState(false);
  const [profileName, setProfileName] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [hasKey, setHasKey] = useState(false);
  const [ready, setReady] = useState(false);
  const [dialog, setDialog] = useState({ configured: false, url: "", model: "", vision_support: "unknown" });
  const [resolvedTarget, setResolvedTarget] = useState(null);
  const [registryBinding, setRegistryBinding] = useState(null);
  const [colabOverride, setColabOverride] = useState({ active: false, url: "", model: "" });
  const [localModels, setLocalModels] = useState([]);
  const [runtime, setRuntime] = useState(null);
  const [clearKey, setClearKey] = useState(false);
  const [keyValue, setKeyValue] = useState("");
  const [chosenPresetId, setChosenPresetId] = useState("");
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [result, setResult] = useState(null);
  const [testResult, setTestResult] = useState(null);
  const lastPresetSnapshotRef = useRef("");

  const selectedProfile = !creatingNew ? profiles.find((p) => p.id === editingId) || null : null;
  const effectiveHasKey = creatingNew ? false : selectedProfile ? Boolean(selectedProfile.key_set) : hasKey;
  const trimmedKey = keyValue.trim();
  const effectiveKeyAction = trimmedKey ? "set" : clearKey && effectiveHasKey && !creatingNew ? "clear" : "keep";
  const keyModified = effectiveKeyAction !== "keep";
  const baselineConfig = {
    ...saved,
    url: creatingNew ? "" : selectedProfile ? selectedProfile.url || "" : saved.url || "",
    model: creatingNew ? "" : selectedProfile ? selectedProfile.model || "" : saved.model || "",
  };
  const baselineProfileName = creatingNew ? "" : selectedProfile?.name || "";
  const camerasModified = loaded && voiceCamerasDirty(savedCameras, cameras);
  const formModified =
    loaded &&
    (formDirty(baselineConfig, config) ||
      camerasModified ||
      profileName.trim() !== baselineProfileName.trim() ||
      keyModified);
  const hasUnsavedProfileInput =
    loaded &&
    (profileName.trim() !== baselineProfileName.trim() ||
      String(config.url || "").trim() !== String(baselineConfig.url || "").trim() ||
      String(config.model || "").trim() !== String(baselineConfig.model || "").trim() ||
      keyModified);
  const dirty = loaded && (creatingNew || formModified);
  const draftSnapshot = JSON.stringify({
    config,
    cameras,
    editingId,
    creatingNew,
    profileName,
    clearKey,
    keyValue,
  });
  const draftSnapshotRef = useRef(draftSnapshot);
  draftSnapshotRef.current = draftSnapshot;
  const saveRef = useRef(null);
  const mountedRef = useRef(true);
  const loadedRef = useRef(false);
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;
  const busyRef = useRef(busy || testing);
  busyRef.current = busy || testing;
  const editingIdRef = useRef(editingId);
  editingIdRef.current = editingId;
  const statusSignalRef = useRef(statusSignal);
  statusSignalRef.current = statusSignal;
  const lastSyncedSignalRef = useRef(statusSignal);
  const wasVisibleRef = useRef(surfaceVisible);
  const refreshInFlightRef = useRef(false);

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

  const apply = useCallback((state, opts = {}) => {
    const nextProfiles = Array.isArray(state.profiles) ? state.profiles : [];
    const activePid = state.active_id || state.active_profile || nextProfiles[0]?.id || "";
    const activeProf = nextProfiles.find((p) => p.id === activePid) || nextProfiles[0] || null;
    const targetEditPid =
      opts.preserveEditingId && nextProfiles.some((p) => p.id === opts.preserveEditingId)
        ? opts.preserveEditingId
        : activePid || "default";
    const editProf = nextProfiles.find((p) => p.id === targetEditPid) || activeProf;
    const rawSettings = state.settings || {};
    const { profiles: _ignoredProfiles, voice_cameras: _ignoredVoiceCameras, ...cleanSettings } = rawSettings;
    const nextCameras = voiceCamerasForm(extractVoiceCamerasConfig(state));
    const derivedSource =
      state.source ||
      cleanSettings.source ||
      (cleanSettings.use_dialog_llm
        ? "dialog_llm"
        : cleanSettings.local_model || cleanSettings.url || cleanSettings.model || nextProfiles.length > 0
          ? "dedicated"
          : "auto");
    const nextSaved = {
      ...defaults,
      ...cleanSettings,
      source: derivedSource,
      active_profile: activePid || cleanSettings.active_profile || "",
    };
    const nextConfig = {
      ...nextSaved,
      url: editProf ? editProf.url || "" : nextSaved.url || "",
      model: editProf ? editProf.model || "" : nextSaved.model || "",
    };
    setProfiles(nextProfiles);
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(targetEditPid);
    setProfileName(editProf?.name || "");
    setSaved(nextSaved);
    setConfig(nextConfig);
    setSavedCameras(nextCameras);
    setCameras(nextCameras);
    setHasKey(activeProf ? Boolean(activeProf.key_set) : Boolean(state.key_configured));
    applyReadOnly(state);
    setClearKey(false);
    setKeyValue("");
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
        apply(state, { preserveEditingId: editingIdRef.current });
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
  const source = visionSource(config, profiles, creatingNew);
  const isCloudSource = source === "cloud" || source.startsWith("cloud:");
  const dialogSupport = dialog.vision_support || "unknown";
  const dialogTextOnly = dialogSupport === "text_only";
  const presetsDisabledAtLimit = !creatingNew && Boolean(selectedProfile) && profiles.length >= 16;
  const localPicked = localModels.find((item) => item.id === config.local_model);
  const update = (field, value) => {
    const nextVal = field === "url" ? cleanUrlInput(value) : value;
    if (field === "url" && chosenPresetId && chosenPresetId !== "custom") {
      setChosenPresetId("");
    }
    setConfig((current) => ({ ...current, [field]: nextVal }));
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

  const confirmDiscard = () =>
    showConfirm("有未保存的改动，切换后会丢弃，继续吗？", {
      title: "丢弃未保存的改动？",
      tone: "warning",
      confirmText: "继续",
    });

  const applySelectedVisionProfile = (prof, switchActive = false) => {
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(prof.id);
    setProfileName(prof.name || "");
    setConfig((current) => ({
      ...current,
      ...(switchActive ? { source: "dedicated", use_dialog_llm: false, local_model: "", active_profile: prof.id } : {}),
      url: prof.url || "",
      model: prof.model || "",
    }));
    setClearKey(false);
    setKeyValue("");
    setResult(null);
    setTestResult(null);
  };

  const selectVisionProfile = async (prof) => {
    if (!creatingNew && prof.id === editingId && isCloudSource) return;
    if (hasUnsavedProfileInput && !(await confirmDiscard())) return;
    lastPresetSnapshotRef.current = "";
    applySelectedVisionProfile(prof, false);
  };

  const startNewVisionProfile = async () => {
    if (profiles.length >= 16) return;
    if (hasUnsavedProfileInput && !(await confirmDiscard())) return;
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    const nextId = profiles.length === 0 ? "default" : generateProfileId("vis");
    setCreatingNew(profiles.length > 0);
    setEditingId(nextId);
    setProfileName("");
    setConfig((current) => ({
      ...current,
      source: "dedicated",
      use_dialog_llm: false,
      local_model: "",
      url: "",
      model: "",
    }));
    setClearKey(false);
    setKeyValue("");
    setResult(null);
    setTestResult(null);
  };

  const cancelNewVisionProfile = () => {
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    const fallback = profiles.find((p) => p.id === (config.active_profile || saved.active_profile)) || profiles[0];
    if (fallback) {
      applySelectedVisionProfile(fallback, false);
    } else {
      setCreatingNew(false);
      setClearKey(false);
      setKeyValue("");
      setResult(null);
      setTestResult(null);
    }
  };

  const applyVisionPreset = async (preset) => {
    if (presetsDisabledAtLimit) return;
    const currentPresetSnap = JSON.stringify({
      name: profileName,
      url: config.url,
      model: config.model,
      clearKey,
      keyValue,
    });
    const untouchedPreset =
      Boolean(lastPresetSnapshotRef.current) && currentPresetSnap === lastPresetSnapshotRef.current;
    if (hasUnsavedProfileInput && !untouchedPreset && !(await confirmDiscard())) return;
    const isCustom = preset.id === "custom";
    let targetPid = editingId || "default";
    if (!creatingNew && selectedProfile) {
      targetPid = generateProfileId("vis");
      setCreatingNew(true);
      setEditingId(targetPid);
    }
    setChosenPresetId(preset.id);
    setClearKey(false);
    setKeyValue("");
    const nextName = isCustom ? "" : preset.name || "";
    const nextUrl = isCustom ? "" : preset.url || "";
    const nextModel = preset.model || "";
    lastPresetSnapshotRef.current = JSON.stringify({
      name: nextName,
      url: nextUrl,
      model: nextModel,
      clearKey: false,
      keyValue: "",
    });
    setProfileName(nextName);
    setConfig((current) => ({
      ...current,
      source: "dedicated",
      use_dialog_llm: false,
      local_model: "",
      url: nextUrl,
      model: nextModel,
    }));
    setResult(null);
    setTestResult(null);
  };

  const handleSourceSelectChange = async (val) => {
    if (val === "cloud:__new__") {
      await startNewVisionProfile();
      return;
    }
    if (hasUnsavedProfileInput && !(await confirmDiscard())) return;
    if (val.startsWith("cloud:")) {
      const pid = val.slice("cloud:".length);
      const chosen = profiles.find((p) => p.id === pid);
      if (chosen) {
        applySelectedVisionProfile(chosen, true);
        return;
      }
    }
    const fallbackProf = profiles.find((p) => p.id === saved.active_profile) || profiles[0] || null;
    lastPresetSnapshotRef.current = "";
    setChosenPresetId("");
    setCreatingNew(false);
    setEditingId(fallbackProf?.id || "default");
    setProfileName(fallbackProf?.name || "");
    setClearKey(false);
    setKeyValue("");
    setConfig((current) => ({
      ...current,
      active_profile: saved.active_profile || "",
      url: fallbackProf?.url || saved.url || "",
      model: fallbackProf?.model || saved.model || "",
      ...visionSourcePatch(val, current, localModels, profiles),
    }));
    setResult(null);
    setTestResult(null);
  };

  const savedActivePid = saved.active_profile || profiles[0]?.id || "default";
  const savedSource = visionSource(saved, profiles, false);
  const activeTargetPid = config.active_profile || saved.active_profile || profiles[0]?.id || "default";
  const editingProfileContent = isCloudSource && (creatingNew || hasUnsavedProfileInput);
  const editingBackupCloud =
    isCloudSource &&
    editingProfileContent &&
    (creatingNew ? profiles.length > 0 : editingId !== savedActivePid || !savedSource.startsWith("cloud"));
  const sourceOrEnableNeedsTest =
    config.enabled &&
    (!saved.enabled ||
      !ready ||
      String(config.source || "") !== String(baselineConfig.source || "") ||
      config.use_dialog_llm !== baselineConfig.use_dialog_llm ||
      String(config.local_model || "") !== String(baselineConfig.local_model || "") ||
      String(config.active_profile || "") !== String(baselineConfig.active_profile || ""));
  const clearingActiveCloudKey =
    config.enabled &&
    isCloudSource &&
    effectiveKeyAction === "clear" &&
    (editingId || "default") === activeTargetPid;
  const usbMissingSelectedDevice = config.enabled && cameras.usb_enabled && !String(cameras.usb_device_id || "").trim();
  const allowedDevicesError = voiceCameraAllowedDevicesError(cameras.allowed_devices);
  const blocked = clearingActiveCloudKey
    ? "启用视觉理解时不能清除当前供应商密钥，请先关闭视觉理解或直接输入新密钥"
    : effectiveKeyAction === "clear" && sourceOrEnableNeedsTest
      ? "请先保存清除密钥，再开启或切换视觉模型"
      : usbMissingSelectedDevice
        ? "开启外置 USB 摄像头前，请先在下方选定一台外置 USB 摄像头"
        : allowedDevicesError;
  const needsTest =
    config.enabled &&
    effectiveKeyAction !== "clear" &&
    (sourceOrEnableNeedsTest ||
      creatingNew ||
      effectiveKeyAction === "set" ||
      (isCloudSource &&
        (String(config.url || "").trim() !== String(baselineConfig.url || "").trim() ||
          String(config.model || "").trim() !== String(baselineConfig.model || "").trim())));

  const buildVisionRequest = ({ activate = false } = {}) => {
    const sourceSwitchedToCloud =
      isCloudSource &&
      Boolean(config.active_profile) &&
      (config.active_profile !== saved.active_profile || saved.use_dialog_llm || Boolean(saved.local_model));
    const targetPid = editingProfileContent ? editingId || activeTargetPid : activeTargetPid;
    const targetCloudProf =
      isCloudSource && !editingProfileContent
        ? profiles.find((p) => p.id === targetPid) || selectedProfile || null
        : null;
    // 保存只存不切换（n211）：仅首个云端供应商（profiles.length === 0）自动设为当前，其余须显式 activate
    const explicitActive =
      isCloudSource && ((editingProfileContent && activate) || profiles.length === 0)
        ? targetPid
        : !editingProfileContent && sourceSwitchedToCloud
          ? config.active_profile
          : isCloudSource && editingProfileContent && (saved.use_dialog_llm || Boolean(saved.local_model))
            ? config.active_profile || saved.active_profile
            : "";
    const settingsPayload = {
      ...config,
      keep_in_history: dialogTextOnly ? false : Boolean(config.keep_in_history),
      voice_cameras: voiceCamerasPayload(cameras),
      ...(targetCloudProf ? { url: targetCloudProf.url || "", model: targetCloudProf.model || "" } : {}),
    };
    delete settingsPayload.active_profile;
    const req = {
      settings: settingsPayload,
      key: { action: effectiveKeyAction, value: effectiveKeyAction === "set" ? trimmedKey : "" },
    };
    if (editingProfileContent && (profiles.length > 0 || creatingNew || profileName.trim())) {
      req.profile_id = targetPid;
      req.name = profileName.trim();
    } else if (isCloudSource && targetCloudProf) {
      req.profile_id = targetCloudProf.id;
      req.name = targetCloudProf.name || "";
    }
    if (explicitActive) {
      req.active_profile = explicitActive;
    }
    return { req, targetPid, explicitActive };
  };

  const save = async ({ activate = false, keepTestResult = false } = {}) => {
    if (isCloudSource && editingProfileContent && (!String(config.url || "").trim() || !String(config.model || "").trim())) {
      setResult({ ok: false, text: "保存失败：请填写有效的模型名称和模型地址" });
      return false;
    }
    // 选了“清除密钥”且已有密钥：保存时才真正删，先确认
    if (effectiveKeyAction === "clear") {
      const name = profileName.trim() || selectedProfile?.name || "当前视觉模型";
      if (!(await showConfirm(
        `保存后将删除「${name}」已保存的 API 密钥，不能恢复；看图功能在重新填写密钥前不可用。`,
        { title: "清除密钥？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "清除密钥并保存" },
      ))) return false;
      if (!mountedRef.current) return false;
    }
    setBusy(true);
    if (!keepTestResult) setTestResult(null);
    const { req, targetPid, explicitActive } = buildVisionRequest({ activate });
    try {
      await voiceApi.visionSave(req);
    } catch (e) {
      if (mountedRef.current) {
        setResult({ ok: false, text: `保存失败：${e.message || "保存失败"}` });
        setBusy(false);
      }
      return false;
    }
    if (!mountedRef.current) return false;
    let effect = "设备下次连接时生效";
    let keptAsBackup = false;
    try {
      const latest = await voiceApi.visionStatus();
      if (!mountedRef.current) return false;
      const latestActive = latest.active_id || latest.active_profile || latest.profiles?.[0]?.id || "";
      keptAsBackup =
        isCloudSource &&
        editingProfileContent &&
        !activate &&
        Boolean(targetPid) &&
        (Boolean(latestActive && targetPid !== latestActive) ||
          Boolean(latest.settings?.use_dialog_llm) ||
          Boolean(latest.settings?.local_model));
      apply(latest, {
        preserveEditingId: isCloudSource ? explicitActive || targetPid : null,
      });
    } catch (e) {
      if (!mountedRef.current) return false;
      // 已经保存成功，只是读回状态失败：按提交的内容记为已保存，不能报“保存失败”
      setSaved((prev) => ({
        ...config,
        keep_in_history: dialogTextOnly ? false : Boolean(config.keep_in_history),
        active_profile: explicitActive || prev.active_profile,
      }));
      setSavedCameras(voiceCamerasForm(voiceCamerasPayload(cameras)));
      setChosenPresetId("");
      setCreatingNew(false);
      setHasKey(effectiveKeyAction === "set" || (effectiveKeyAction === "keep" && effectiveHasKey));
      setClearKey(false);
      setKeyValue("");
      effect += ` · 读取最新状态失败：${e.message || "未知错误"}`;
    }
    if (keptAsBackup) {
      effect = `当前使用不变 · ${effect}`;
    }
    setResult({ ok: true, text: savedNoteText("视觉设置", effect) });
    setBusy(false);
    return true;
  };
  saveRef.current = save;

  const runTest = async (draftReq = undefined, { forSave = false, expectedSnapshot } = {}) => {
    const snapshot = expectedSnapshot ?? draftSnapshotRef.current;
    setTesting(true);
    setTestResult(null);
    try {
      const outcome = await voiceApi.visionTest(draftReq);
      if (!mountedRef.current) return false;
      if (draftSnapshotRef.current !== snapshot) {
        if (forSave) {
          setTestResult({ ok: false, text: "测试期间表单已修改，未保存，请再点一次" });
        }
        return false;
      }
      setTestResult({ ok: true, text: `测试通过（${outcome.elapsed_ms} ms）：${outcome.preview || "已返回结果"}` });
      void voiceApi.visionStatus().then((st) => {
        if (mountedRef.current) applyReadOnly(st);
      }).catch(() => {});
      return true;
    } catch (e) {
      if (mountedRef.current) {
        void voiceApi.visionStatus().then((st) => {
          if (mountedRef.current) applyReadOnly(st);
        }).catch(() => {});
        if (draftSnapshotRef.current !== snapshot) {
          if (forSave) {
            setTestResult({ ok: false, text: "测试期间表单已修改，未保存，请再点一次" });
          }
          return false;
        }
        setTestResult({ ok: false, text: e.message || "视觉模型连接失败" });
      }
      return false;
    } finally {
      if (mountedRef.current) {
        setTesting(false);
      }
    }
  };

  // 对齐识别 / 大模型 / 合成 / Jev：「测试并使用」先拿内存草稿试连，测试通过且测试期间表单未变才落盘保存；失败不覆盖旧配置与旧密钥。
  const testAndUse = async () => {
    const snapshot = draftSnapshotRef.current;
    const { req } = buildVisionRequest({ activate: true });
    setResult(null);
    const ok = await runTest(req, { forSave: true, expectedSnapshot: snapshot });
    if (ok && mountedRef.current && draftSnapshotRef.current === snapshot) {
      await saveRef.current?.({ activate: true, keepTestResult: true });
    }
  };

  const deleteCurrentProfile = async () => {
    if (!selectedProfile) return;
    const labelName = formatCloudProfileLabel(selectedProfile, "vision");
    const ok = await showConfirm(
      profiles.length > 1
        ? `删除已保存的视觉供应商“${labelName}”及其本机密钥？其余 ${profiles.length - 1} 套云端视觉配置会保留。`
        : `删除视觉供应商“${labelName}”及其本机密钥？`,
      { title: "删除视觉供应商", tone: "warning", danger: true, confirmText: "删除" },
    );
    if (!ok || !mountedRef.current) return;
    setBusy(true);
    setResult(null);
    setTestResult(null);
    try {
      const nextState = await voiceApi.visionSave({ delete_profile_id: selectedProfile.id });
      if (!mountedRef.current) return;
      apply(nextState);
      setResult({ ok: true, text: `已删除视觉供应商“${labelName}”` });
    } catch (e) {
      if (mountedRef.current) {
        setResult({ ok: false, text: `删除失败：${e.message || "删除失败"}` });
      }
    } finally {
      if (mountedRef.current) {
        setBusy(false);
      }
    }
  };

  const inspectingInactiveCloudPill =
    isCloudSource && !colabOverride.active && Boolean(selectedProfile) && selectedProfile.id !== savedActivePid;
  const canTestCurrentView = inspectingInactiveCloudPill
    ? Boolean(selectedProfile.url && selectedProfile.model)
    : ready;
  const test = () => {
    if (inspectingInactiveCloudPill && selectedProfile) {
      const { active_profile: _ignoredActive, ...cleanSettings } = config;
      void runTest({
        profile_id: selectedProfile.id,
        settings: {
          ...cleanSettings,
          keep_in_history: dialogTextOnly ? false : Boolean(cleanSettings.keep_in_history),
          voice_cameras: voiceCamerasPayload(cameras),
          use_dialog_llm: false,
          local_model: "",
          url: selectedProfile.url || "",
          model: selectedProfile.model || "",
        },
        key: { action: "keep", value: "" },
      });
      return;
    }
    void runTest();
  };
  const autoLocalModel =
    localModels.find((item) => item.id === saved.local_model && item.installed) ||
    localModels.find((item) => item.installed) ||
    null;
  const autoCloudProf =
    profiles.find((p) => p.id === (saved.active_profile || profiles[0]?.id) && p.url && p.model && p.key_set) ||
    null;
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
    if (autoCloudProf || (profiles.length === 0 && saved.url && saved.model && hasKey)) {
      const label = autoCloudProf ? formatCloudProfileLabel(autoCloudProf, "vision") : saved.model;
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
  const activeSavedProf = profiles.find((p) => p.id === saved.active_profile) || profiles[0] || null;
  const multiSuffix = profiles.length > 1 ? `（已存 ${profiles.length} 套）` : "";
  const autoSummaryTail = (() => {
    if (resolvedTarget?.kind === "local") return `自动 · 本地 ${resolvedTarget.label || resolvedTarget.model}`;
    if (resolvedTarget?.kind === "cloud") return `自动 · ${resolvedTarget.label || resolvedTarget.model}`;
    if (resolvedTarget?.kind === "dialog_llm") return `自动 · 继承 ${resolvedTarget.model}`;
    if (resolvedTarget?.kind === "dialog_text_only") return `自动 · ${resolvedTarget.model} 不支持看图`;
    if (autoLocalModel) return `自动 · 本地 ${autoLocalModel.label}`;
    if (autoCloudProf) return `自动 · ${formatCloudProfileLabel(autoCloudProf, "vision")}`;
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
                : activeSavedProf && (activeSavedProf.name || profiles.length > 1)
                  ? `已开启 · ${formatCloudProfileLabel(activeSavedProf, "vision")}${multiSuffix}`
                  : `已开启 · ${saved.model || "未填模型"}`;
  return (
    <VoiceGroup
      id="vision"
      title="视觉理解"
      label="语音视觉模型"
      summary={summary}
      tone={colabOverride.active || saved.enabled ? "ok" : undefined}
      persistFold={false}
      actionLabel={profiles.length > 0 || saved.enabled ? "新增 / 修改" : "去配置"}
      dirty={dirty}
    >
      <p className="voice-muted">默认关闭。开启后允许小智拍照请模型解释，不会自动开摄像头，结果也不能控制机器；选云端或对话模型时会上传照片，选本地模型仅在本机处理。</p>
      {registryBinding && (registryBinding.binding_mode === "registry_ref" || registryBinding.binding_mode === "corrupted") ? (
        <div
          className={`voice-hint ${registryBinding.valid ? "voice-hint--ok" : "voice-hint--bad"} voice-inline`}
          id="voice-registry-banner-vision"
          role="status"
        >
          <span>
            云端视觉已由「账号与模型」统一接管（{registryBinding.provider_name || "未知账号"} · {registryBinding.model_id || "—"}
            {registryBinding.reason ? ` · ${registryBinding.reason}` : ""}）。本页仍可开关视觉与本地模型。
          </span>
          <button
            type="button"
            className="voice-link-btn"
            id="voice-registry-goto-vision"
            onClick={() => requestAiRegistryGoto({ slot: "voice_vision", view: "slots" })}
          >
            去修改 ↗
          </button>
        </div>
      ) : null}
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
            <option value="local">本地视觉模型（断网可用，照片不出电脑）</option>
            {profiles.length > 0 ? (
              <>
                {profiles.map((prof) => (
                  <option key={prof.id} value={`cloud:${prof.id}`}>
                    云端 · {formatCloudProfileLabel(prof, "vision")}
                  </option>
                ))}
                {profiles.length < 16 && <option value="cloud:__new__">+ 新增云端视觉供应商…</option>}
              </>
            ) : (
              <option value="cloud">云端视觉模型（填地址与密钥）</option>
            )}
            <option value="dialog">当前对话大模型（需支持看图）</option>
          </select>
        </label>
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
                <span>{localPicked.label} 还没下载：先到“本地模型”的“视觉理解”里下载，再回来保存。</span>
                <button type="button" className="voice-link-btn" onClick={() => focusVoiceGroup("local-models", "voice-local-group-vision")} id="voice-vision-local-goto">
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
        {isCloudSource && (
          <>
            {(profiles.length > 0 || creatingNew) && (
              <div className="voice-profile-bar voice-wide" id="voice-vision-profile-bar" role="tablist" aria-label="已保存的云端视觉供应商">
                {profiles.map((prof) => {
                  const isSelected = !creatingNew && prof.id === editingId;
                  const isCurrent = prof.id === (saved.active_profile || profiles[0]?.id) && savedSource.startsWith("cloud");
                  return (
                    <button
                      type="button"
                      role="tab"
                      aria-selected={isSelected}
                      key={prof.id}
                      className={`voice-profile-pill${isSelected ? " is-selected" : ""}${isCurrent ? " is-current" : ""}`}
                      disabled={busy || testing}
                      onClick={() => void selectVisionProfile(prof)}
                      id={`voice-vision-profile-item-${prof.id}`}
                    >
                      <span>{formatCloudProfileLabel(prof, "vision")}</span>
                      {isCurrent && <small className="voice-profile-badge">使用中</small>}
                    </button>
                  );
                })}
                {creatingNew ? (
                  <span className="voice-profile-pill is-selected" id="voice-vision-profile-new-tag">
                    新建供应商
                  </span>
                ) : (
                  profiles.length < 16 && (
                    <button
                      type="button"
                      className="voice-profile-pill voice-profile-pill--add"
                      disabled={busy || testing}
                      onClick={() => void startNewVisionProfile()}
                      id="voice-vision-profile-add"
                    >
                      <Plus size={12} /> 新增供应商
                    </button>
                  )
                )}
              </div>
            )}
            <div className="voice-preset-row voice-wide" id="voice-vision-vendor-presets">
              <span className="voice-preset-label">常用厂商：</span>
              {(() => {
                const activePresetId = activeVendorPresetId("vision", config, chosenPresetId);
                return CLOUD_VENDOR_PRESETS.vision.map((preset) => {
                  const isPresetActive = activePresetId === preset.id;
                  return (
                    <button
                      type="button"
                      key={preset.id}
                      className={`voice-preset-chip${isPresetActive ? " is-active" : ""}`}
                      disabled={busy || testing || presetsDisabledAtLimit}
                      title={presetsDisabledAtLimit ? "最多 16 个，先删一个" : undefined}
                      onClick={() => void applyVisionPreset(preset)}
                      id={`voice-vision-preset-${preset.id}`}
                    >
                      {preset.label}
                    </button>
                  );
                });
              })()}
              {presetsDisabledAtLimit && <span className="voice-muted">最多 16 个，先删一个</span>}
            </div>
            <div className="voice-field voice-wide">
              <div className="voice-field-head">
                <label htmlFor="voice-vision-key-input">
                  API Key（{effectiveKeyAction === "clear" ? "保存后清除" : effectiveHasKey ? "已保存，留空不修改" : "未设置"}）
                </label>
                {effectiveHasKey && !creatingNew && (
                  <button
                    type="button"
                    className="voice-link-btn"
                    disabled={busy || testing}
                    onClick={() => {
                      setClearKey((prev) => !prev);
                      setKeyValue("");
                      setResult(null);
                      setTestResult(null);
                    }}
                    id="voice-vision-key-clear-toggle"
                  >
                    {clearKey && !trimmedKey ? "保留原密钥" : "清除已存密钥"}
                  </button>
                )}
              </div>
              <input
                className="text-input"
                aria-label="新的视觉模型 API 密钥"
                type="password"
                autoComplete="new-password"
                value={keyValue}
                placeholder={
                  clearKey && !trimmedKey
                    ? "保存后将清除已保存密钥（直接输入新密钥可替换）"
                    : effectiveHasKey
                      ? "已保存密钥（留空表示不修改）"
                      : "填写视觉模型 API Key"
                }
                disabled={busy || testing}
                onChange={(e) => {
                  const nextVal = e.target.value;
                  setKeyValue(nextVal);
                  if (nextVal.trim()) setClearKey(false);
                  setResult(null);
                  setTestResult(null);
                }}
                id="voice-vision-key-input"
              />
            </div>
            {(() => {
              const activePresetId = activeVendorPresetId("vision", config, chosenPresetId);
              const matchedPreset = CLOUD_VENDOR_PRESETS.vision.find((p) => p.id === activePresetId && p.id !== "custom") || null;
              const trimmedModel = String(config.model || "").trim();
              const trimmedName = String(profileName || "").trim();
              const autoOpen = Boolean(
                !matchedPreset
                || !trimmedModel
                || (matchedPreset.model && trimmedModel !== matchedPreset.model)
                || (trimmedName && trimmedName !== (matchedPreset.name || ""))
                || result?.ok === false
                || testResult?.ok === false,
              );
              const foldHint = [config.model || "未填模型", config.url || "未填地址"].join(" · ");
              return (
                <div className="voice-wide">
                  <AdvancedFold
                    key={editingId}
                    id="voice-vision-advanced"
                    label="高级：接口地址、模型名与备注"
                    hint={foldHint}
                    autoOpen={autoOpen}
                  >
                    <div className="voice-form-grid">
                      <label>
                        <span>模型地址（OpenAI 兼容）</span>
                        <input className="text-input mono" value={config.url} disabled={busy || testing} placeholder="https://example.com/v1" onChange={(e) => update("url", e.target.value)} id="voice-vision-url" />
                      </label>
                      <label>
                        <span>视觉模型名称</span>
                        <input className="text-input mono" value={config.model} disabled={busy || testing} placeholder="视觉模型 ID" onChange={(e) => update("model", e.target.value)} id="voice-vision-model" />
                      </label>
                      <label className="voice-wide">
                        <span>备注名称（可选，显示在上方看图来源下拉框）</span>
                        <input
                          className="text-input"
                          value={profileName}
                          disabled={busy || testing}
                          placeholder="如：百炼视觉"
                          onChange={(e) => {
                            setProfileName(e.target.value);
                            setResult(null);
                            setTestResult(null);
                          }}
                          id="voice-vision-profile-label"
                        />
                      </label>
                    </div>
                  </AdvancedFold>
                </div>
              );
            })()}
          </>
        )}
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
        primaryOverride={
          dirty && needsTest ? (
            <>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void testAndUse()}
                disabled={busy || testing}
                id="voice-vision-save"
                title={
                  editingBackupCloud
                    ? "测试通过后保存，并将该供应商设为当前使用"
                    : "先测试草稿连接，通过后保存并设为当前使用"
                }
              >
                <FlaskConical size={13} /> {testing ? "测试中…" : busy ? "保存中…" : "测试并使用"}
              </button>
              <button
                type="button"
                className="btn btn-ghost"
                onClick={() => void save({ activate: false })}
                disabled={busy || testing}
                id="voice-vision-save-only"
                title={
                  editingBackupCloud
                    ? "只保存修改，不测试、不改当前使用的供应商"
                    : "跳过连接测试直接保存"
                }
              >
                只保存
              </button>
            </>
          ) : null
        }
        result={result}
        onSave={() => void save()}
        extra={
          <>
            {/* 需先测草稿时主按钮已含测试；启用且未标记清除密钥、未处于草稿待测态时单独给「测试模型」 */}
            {config.enabled && effectiveKeyAction !== "clear" && !(dirty && needsTest) && (
              <button type="button" className="btn btn-ghost" id="voice-vision-test" disabled={busy || testing || !canTestCurrentView} onClick={test} title="只发送程序生成的小图，不调用摄像头">
                <FlaskConical size={13} /> {testing ? "测试中…" : "测试模型"}
              </button>
            )}
            {isCloudSource && creatingNew && profiles.length > 0 ? (
              <button type="button" className="btn btn-ghost" disabled={busy || testing} onClick={cancelNewVisionProfile} id="voice-vision-cancel-new">
                取消新建
              </button>
            ) : (
              isCloudSource &&
              selectedProfile && (
                <button type="button" className="btn btn-ghost" disabled={busy || testing} onClick={deleteCurrentProfile} id="voice-vision-profile-delete">
                  <Trash2 size={13} /> 删除此项
                </button>
              )
            )}
            {dirty && needsTest && editingBackupCloud && !result && (
              <span className="voice-muted" id="voice-vision-backup-save-hint">
                「测试并使用」通过后会切换为当前供应商；不切换请点「只保存」
              </span>
            )}
          </>
        }
      />
    </VoiceGroup>
  );
}
