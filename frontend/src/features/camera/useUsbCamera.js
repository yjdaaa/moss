import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { isTauriHost } from "../../shared/api/authSession.js";
import {
  CAMERA_WINDOW_HIDDEN_EVENT,
  DEFAULT_USB_CAMERA_PREFS,
  USB_CAMERA_PREFS_KEY,
  normalizeUsbCameraPrefs,
  normalizeVideoInputDevices,
  resolveUsbVideoConstraints,
  usbCameraErrorText,
  usbCameraSupportView,
} from "./cameraState.js";

function readUsbCameraPrefs() {
  try {
    const raw = globalThis.localStorage?.getItem(USB_CAMERA_PREFS_KEY);
    if (!raw) return { ...DEFAULT_USB_CAMERA_PREFS };
    return normalizeUsbCameraPrefs(JSON.parse(raw));
  } catch {
    return { ...DEFAULT_USB_CAMERA_PREFS };
  }
}

function writeUsbCameraPrefs(next) {
  try {
    globalThis.localStorage?.setItem(
      USB_CAMERA_PREFS_KEY,
      JSON.stringify(normalizeUsbCameraPrefs(next)),
    );
  } catch {
    // 存储受限时仅在当前会话生效
  }
}

const EMPTY_HW_CONTROLS = Object.freeze({
  canLockFocus: false,
  canLockExposure: false,
  focusLocked: false,
  exposureLocked: false,
  focusAutoMode: "continuous",
  exposureAutoMode: "continuous",
});
const USB_FRAME_FREEZE_TIMEOUT_MS = 3000;
const USB_FRAME_FREEZE_CHECK_MS = 1000;
const USB_FRAME_FROZEN_NOTICE = "画面已停住，请重新点击「打开摄像头」";

function pickAutoControlMode(modes) {
  if (modes.includes("continuous")) return "continuous";
  if (modes.includes("single-shot")) return "single-shot";
  const fallback = modes.find((m) => m && m !== "manual");
  return fallback || "continuous";
}

function readTrackHardwareControls(track) {
  if (!track || typeof track.getCapabilities !== "function") {
    return { ...EMPTY_HW_CONTROLS };
  }
  try {
    const caps = track.getCapabilities() || {};
    const settings = typeof track.getSettings === "function" ? (track.getSettings() || {}) : {};
    const focusModes = Array.isArray(caps.focusMode) ? caps.focusMode : [];
    const exposureModes = Array.isArray(caps.exposureMode) ? caps.exposureMode : [];
    const canLockFocus = focusModes.includes("manual");
    const canLockExposure = exposureModes.includes("manual");
    return {
      canLockFocus,
      canLockExposure,
      focusLocked: canLockFocus && settings.focusMode === "manual",
      exposureLocked: canLockExposure && settings.exposureMode === "manual",
      focusAutoMode: pickAutoControlMode(focusModes),
      exposureAutoMode: pickAutoControlMode(exposureModes),
    };
  } catch {
    return { ...EMPTY_HW_CONTROLS };
  }
}

function stopMediaStream(stream) {
  if (!stream) return;
  try {
    for (const track of stream.getTracks()) {
      try {
        track.onended = null;
        track.stop();
      } catch {
        // 停止已失效轨道时静默兜底
      }
    }
  } catch {
    // 忽略异常流对象
  }
}

/**
 * 本机 USB 摄像头采集生命周期 Hook（Phase 1）：
 * - 打开页面绝不自动调用 `getUserMedia`；
 * - 切设备前先停旧流再开新流，绝不静默退回电脑内置摄像头；
 * - 切源、隐藏、收进托盘、离页、卸载或设备拔出时立即释放全部轨道。
 */
export function useUsbCamera({
  active = true,
  isRemote = false,
  isAndroid = false,
} = {}) {
  const initialPrefs = useMemo(() => readUsbCameraPrefs(), []);
  const [status, setStatus] = useState("idle"); // idle | starting | live | error
  const [devices, setDevices] = useState([]);
  const [devicesEnumerated, setDevicesEnumerated] = useState(false);
  const [devicesRedacted, setDevicesRedacted] = useState(false);
  const [selectedDeviceId, setSelectedDeviceId] = useState(initialPrefs.deviceId);
  const [resolutionPreset, setResolutionPresetState] = useState(initialPrefs.resolution);
  const [fpsPreset, setFpsPresetState] = useState(initialPrefs.fps);
  const [hardwareControls, setHardwareControls] = useState(() => ({ ...EMPTY_HW_CONTROLS }));
  const [activeDeviceLabel, setActiveDeviceLabel] = useState("");
  const [resolution, setResolution] = useState(null); // { width, height } | null
  const [fps, setFps] = useState(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  const videoRef = useRef(null);
  const streamRef = useRef(null);
  const reqGenRef = useRef(0);
  const enumGenRef = useRef(0);
  const mountedRef = useRef(true);
  const activeRef = useRef(active);
  const selectedDeviceRef = useRef(initialPrefs.deviceId);
  const resolutionPresetRef = useRef(initialPrefs.resolution);
  const fpsPresetRef = useRef(initialPrefs.fps);
  const statusRef = useRef("idle");
  const vfcIdRef = useRef(null);
  const freezeTimerRef = useRef(null);
  const lastFrameAtRef = useRef(0);
  const frameFrozenRef = useRef(false);
  const fpsWindowRef = useRef({ startedAt: 0, frames: 0 });
  const hideListenerRef = useRef({ required: false, ready: false, promise: null });

  activeRef.current = active;

  const persistPrefs = useCallback((patch = {}) => {
    const next = normalizeUsbCameraPrefs({
      deviceId: patch.deviceId !== undefined ? patch.deviceId : selectedDeviceRef.current,
      resolution: patch.resolution !== undefined ? patch.resolution : resolutionPresetRef.current,
      fps: patch.fps !== undefined ? patch.fps : fpsPresetRef.current,
    });
    writeUsbCameraPrefs(next);
  }, []);

  const setStatusSync = useCallback((next) => {
    statusRef.current = next;
    setStatus(next);
  }, []);

  useEffect(() => {
    selectedDeviceRef.current = selectedDeviceId;
  }, [selectedDeviceId]);

  useEffect(() => {
    resolutionPresetRef.current = resolutionPreset;
  }, [resolutionPreset]);

  useEffect(() => {
    fpsPresetRef.current = fpsPreset;
  }, [fpsPreset]);

  const support = useMemo(() => {
    const nav = typeof navigator !== "undefined" ? navigator : null;
    const hasMediaDevices = Boolean(nav?.mediaDevices && typeof nav.mediaDevices.getUserMedia === "function");
    const isSecureContext = typeof window === "undefined" ? true : Boolean(window.isSecureContext);
    return usbCameraSupportView({
      remote: isRemote,
      isAndroid,
      isSecureContext,
      hasMediaDevices,
    });
  }, [isRemote, isAndroid]);

  const cancelFpsLoop = useCallback(() => {
    const videoEl = videoRef.current;
    if (vfcIdRef.current != null && videoEl && typeof videoEl.cancelVideoFrameCallback === "function") {
      try {
        videoEl.cancelVideoFrameCallback(vfcIdRef.current);
      } catch {
        // 忽略已卸载视频元素的取消错误
      }
    }
    vfcIdRef.current = null;
    if (freezeTimerRef.current) {
      clearInterval(freezeTimerRef.current);
      freezeTimerRef.current = null;
    }
    lastFrameAtRef.current = 0;
    frameFrozenRef.current = false;
    fpsWindowRef.current = { startedAt: 0, frames: 0 };
  }, []);

  const refreshDevices = useCallback(async () => {
    const md = typeof navigator !== "undefined" ? navigator.mediaDevices : null;
    if (!md || typeof md.enumerateDevices !== "function") return null;
    enumGenRef.current += 1;
    const enumGen = enumGenRef.current;
    try {
      const rawList = await md.enumerateDevices();
      const list = normalizeVideoInputDevices(rawList);
      if (!mountedRef.current || enumGenRef.current !== enumGen) {
        return null;
      }
      const hasRedactedVideoInput =
        list.length === 0
        && Array.isArray(rawList)
        && rawList.some((d) => d?.kind === "videoinput" && !String(d?.deviceId || "").trim());
      setDevices(list);
      setDevicesEnumerated(true);
      setDevicesRedacted(hasRedactedVideoInput);
      if (!selectedDeviceRef.current && list.length > 0) {
        selectedDeviceRef.current = list[0].deviceId;
        setSelectedDeviceId(list[0].deviceId);
      }
      return list;
    } catch {
      return null;
    }
  }, []);

  const stop = useCallback(({ reasonNotice = "", keepError = false } = {}) => {
    reqGenRef.current += 1;
    cancelFpsLoop();
    const currentStream = streamRef.current;
    streamRef.current = null;
    stopMediaStream(currentStream);
    const videoEl = videoRef.current;
    if (videoEl) {
      try {
        videoEl.pause?.();
        videoEl.srcObject = null;
      } catch {
        // 忽略 DOM 清理异常
      }
    }
    statusRef.current = "idle";
    if (!mountedRef.current) return;
    setStatusSync("idle");
    setResolution(null);
    setFps(null);
    setActiveDeviceLabel("");
    setHardwareControls({ ...EMPTY_HW_CONTROLS });
    if (!keepError) setError("");
    setNotice(reasonNotice || "");
  }, [cancelFpsLoop, setStatusSync]);

  const attachFpsLoop = useCallback((videoEl, gen) => {
    cancelFpsLoop();
    if (!videoEl || typeof videoEl.requestVideoFrameCallback !== "function") return;
    fpsWindowRef.current = { startedAt: 0, frames: 0 };
    lastFrameAtRef.current = Date.now();
    frameFrozenRef.current = false;
    freezeTimerRef.current = setInterval(() => {
      if (
        !mountedRef.current
        || reqGenRef.current !== gen
        || streamRef.current == null
        || (typeof document !== "undefined" && document.hidden)
      ) {
        return;
      }
      if (lastFrameAtRef.current > 0 && Date.now() - lastFrameAtRef.current >= USB_FRAME_FREEZE_TIMEOUT_MS) {
        if (!frameFrozenRef.current) {
          frameFrozenRef.current = true;
          fpsWindowRef.current = { startedAt: 0, frames: 0 };
          setFps(null);
          setNotice(USB_FRAME_FROZEN_NOTICE);
        }
      }
    }, USB_FRAME_FREEZE_CHECK_MS);
    const onFrame = (now) => {
      if (!mountedRef.current || reqGenRef.current !== gen || streamRef.current == null) {
        vfcIdRef.current = null;
        return;
      }
      lastFrameAtRef.current = Date.now();
      if (frameFrozenRef.current) {
        frameFrozenRef.current = false;
        setNotice((prev) => (prev === USB_FRAME_FROZEN_NOTICE ? "" : prev));
      }
      const win = fpsWindowRef.current;
      if (win.startedAt === 0) {
        win.startedAt = now;
        win.frames = 0;
      } else {
        win.frames += 1;
        const elapsed = now - win.startedAt;
        if (elapsed >= 1000) {
          const measured = (win.frames * 1000) / elapsed;
          if (Number.isFinite(measured) && measured > 0) {
            setFps(Math.min(120, Math.round(measured * 10) / 10));
          }
          win.startedAt = now;
          win.frames = 0;
        }
      }
      if (videoEl.videoWidth > 0 && videoEl.videoHeight > 0) {
        setResolution((prev) =>
          prev && prev.width === videoEl.videoWidth && prev.height === videoEl.videoHeight
            ? prev
            : { width: videoEl.videoWidth, height: videoEl.videoHeight },
        );
      }
      vfcIdRef.current = videoEl.requestVideoFrameCallback(onFrame);
    };
    vfcIdRef.current = videoEl.requestVideoFrameCallback(onFrame);
  }, [cancelFpsLoop]);

  const start = useCallback(async (requestedDeviceId = undefined, overrides = {}) => {
    if (!support.supported) {
      setError(support.reason || "当前环境不支持本机摄像头预览");
      setStatusSync("error");
      return false;
    }
    const targetId = requestedDeviceId !== undefined ? requestedDeviceId : selectedDeviceRef.current;
    const targetResolution = overrides.resolution ?? resolutionPresetRef.current;
    const targetFps = overrides.fps ?? fpsPresetRef.current;
    // 启动或切设备前先彻底停止旧流，防止多流并存或被系统拒绝打开
    reqGenRef.current += 1;
    const gen = reqGenRef.current;
    cancelFpsLoop();
    const oldStream = streamRef.current;
    streamRef.current = null;
    stopMediaStream(oldStream);
    if (videoRef.current) {
      try {
        videoRef.current.pause?.();
        videoRef.current.srcObject = null;
      } catch {
        // 忽略清理异常
      }
    }

    setStatusSync("starting");
    setError("");
    setNotice("");
    setResolution(null);
    setFps(null);
    setActiveDeviceLabel("");
    setHardwareControls({ ...EMPTY_HW_CONTROLS });

    // 桌面 Tauri 环境必须确认托盘停流监听已就绪，防止监听接口缺失或注册失败时窗口隐藏后继续采集（修复 I12）
    const hideListener = hideListenerRef.current;
    if (hideListener.required) {
      if (hideListener.promise) {
        await hideListener.promise;
      }
      if (
        !mountedRef.current
        || reqGenRef.current !== gen
        || !activeRef.current
        || (typeof document !== "undefined" && document.hidden)
      ) {
        return false;
      }
      if (!hideListenerRef.current.ready) {
        setStatusSync("error");
        setError("桌面托盘停流监听初始化失败（接口缺失或注册异常），为保护隐私已阻止开启本机摄像头，请刷新页面或重启应用。");
        return false;
      }
    }

    let stream = null;
    try {
      const md = navigator.mediaDevices;
      try {
        stream = await md.getUserMedia(
          resolveUsbVideoConstraints({
            deviceId: targetId,
            resolution: targetResolution,
            fps: targetFps,
            strict: true,
          }),
        );
      } catch (firstErr) {
        // 首次请求返回前若已停止、切源、隐藏或卸载，禁止再发第二次降级请求
        if (
          !mountedRef.current
          || reqGenRef.current !== gen
          || !activeRef.current
          || (typeof document !== "undefined" && document.hidden)
        ) {
          return false;
        }
        // 仅当不是指定 deviceId 失效导致的 OverconstrainedError 时放宽分辨率/帧率再试一次，
        // 严禁在用户选定的 USB 摄像头拔出时悄悄回退到笔记本内置摄像头
        const name = String(firstErr?.name || "");
        const constraint = String(firstErr?.constraint || "");
        const deviceIdFailed = Boolean(targetId) && (constraint === "deviceId" || name === "NotFoundError");
        if (
          !deviceIdFailed
          && (name === "OverconstrainedError" || name === "ConstraintNotSatisfiedError")
        ) {
          stream = await md.getUserMedia(
            resolveUsbVideoConstraints({
              deviceId: targetId,
              resolution: targetResolution,
              fps: targetFps,
              strict: false,
            }),
          );
        } else {
          throw firstErr;
        }
      }

      // 异步授权返回前若已切源、隐藏窗口、停止或卸载，立即丢弃新流并停止轨道
      if (
        !mountedRef.current
        || reqGenRef.current !== gen
        || !activeRef.current
        || (typeof document !== "undefined" && document.hidden)
      ) {
        stopMediaStream(stream);
        return false;
      }

      const videoTrack = stream.getVideoTracks?.()[0] || null;
      if (!videoTrack) {
        stopMediaStream(stream);
        throw new Error("摄像头未返回视频轨道");
      }

      streamRef.current = stream;
      const settings = typeof videoTrack.getSettings === "function" ? videoTrack.getSettings() : {};
      const actualDeviceId = typeof settings.deviceId === "string" && settings.deviceId
        ? settings.deviceId
        : targetId;

      if (actualDeviceId) {
        setSelectedDeviceId(actualDeviceId);
        selectedDeviceRef.current = actualDeviceId;
        persistPrefs({ deviceId: actualDeviceId, resolution: targetResolution, fps: targetFps });
      }
      if (Number(settings.width) > 0 && Number(settings.height) > 0) {
        setResolution({ width: Math.round(settings.width), height: Math.round(settings.height) });
      }
      if (Number(settings.frameRate) > 0) {
        setFps(Math.round(settings.frameRate * 10) / 10);
      }
      setHardwareControls(readTrackHardwareControls(videoTrack));

      videoTrack.onended = () => {
        if (!mountedRef.current || reqGenRef.current !== gen) return;
        reqGenRef.current += 1;
        cancelFpsLoop();
        const endedStream = streamRef.current;
        streamRef.current = null;
        stopMediaStream(endedStream);
        if (videoRef.current) {
          try {
            videoRef.current.pause?.();
            videoRef.current.srcObject = null;
          } catch {
            // 忽略清理异常
          }
        }
        setStatusSync("error");
        setResolution(null);
        setFps(null);
        setActiveDeviceLabel("");
        setHardwareControls({ ...EMPTY_HW_CONTROLS });
        setNotice("");
        setError("所选摄像头已断开连接，请检查 USB 接线后重新点击「打开摄像头」（重新插回后将自动识别）。");
        void refreshDevices();
      };

      const videoEl = videoRef.current;
      if (videoEl) {
        videoEl.srcObject = stream;
        if (typeof videoEl.play === "function") {
          await videoEl.play();
        }
        if (
          reqGenRef.current !== gen
          || !mountedRef.current
          || !activeRef.current
          || (typeof document !== "undefined" && document.hidden)
        ) {
          stopMediaStream(stream);
          if (streamRef.current === stream) streamRef.current = null;
          if (videoEl.srcObject === stream) {
            try {
              videoEl.pause?.();
              videoEl.srcObject = null;
            } catch {
              // 忽略 DOM 清理异常
            }
          }
          return false;
        }
        if (videoEl.videoWidth > 0 && videoEl.videoHeight > 0) {
          setResolution({ width: videoEl.videoWidth, height: videoEl.videoHeight });
        }
        attachFpsLoop(videoEl, gen);
      }

      setActiveDeviceLabel(videoTrack.label || "本机摄像头");
      setStatusSync("live");
      const list = await refreshDevices();
      if (list && mountedRef.current && reqGenRef.current === gen) {
        const matched = list.find((item) => item.deviceId === actualDeviceId);
        setActiveDeviceLabel(matched?.label || videoTrack.label || "本机摄像头");
      }
      return true;
    } catch (err) {
      stopMediaStream(stream);
      if (stream && streamRef.current === stream) {
        streamRef.current = null;
      }
      if (stream && videoRef.current?.srcObject === stream) {
        try {
          videoRef.current.pause?.();
          videoRef.current.srcObject = null;
        } catch {
          // 忽略 DOM 清理异常
        }
      }
      if (mountedRef.current && reqGenRef.current === gen) {
        setStatusSync("error");
        setResolution(null);
        setFps(null);
        setActiveDeviceLabel("");
        setError(usbCameraErrorText(err));
        void refreshDevices();
      }
      return false;
    }
  }, [attachFpsLoop, cancelFpsLoop, persistPrefs, refreshDevices, setStatusSync, support]);

  const selectDevice = useCallback((nextId) => {
    const normalized = String(nextId || "");
    setSelectedDeviceId(normalized);
    selectedDeviceRef.current = normalized;
    persistPrefs({ deviceId: normalized });
    if (statusRef.current === "live" || statusRef.current === "starting") {
      void start(normalized);
    }
  }, [persistPrefs, start]);

  const selectResolutionPreset = useCallback((nextResolution) => {
    const normalized = normalizeUsbCameraPrefs({
      deviceId: selectedDeviceRef.current,
      resolution: nextResolution,
      fps: fpsPresetRef.current,
    }).resolution;
    setResolutionPresetState(normalized);
    resolutionPresetRef.current = normalized;
    persistPrefs({ resolution: normalized });
    if (statusRef.current === "live" || statusRef.current === "starting") {
      void start(undefined, { resolution: normalized, fps: fpsPresetRef.current });
    }
  }, [persistPrefs, start]);

  const selectFpsPreset = useCallback((nextFps) => {
    const normalized = normalizeUsbCameraPrefs({
      deviceId: selectedDeviceRef.current,
      resolution: resolutionPresetRef.current,
      fps: nextFps,
    }).fps;
    setFpsPresetState(normalized);
    fpsPresetRef.current = normalized;
    persistPrefs({ fps: normalized });
    if (statusRef.current === "live" || statusRef.current === "starting") {
      void start(undefined, { resolution: resolutionPresetRef.current, fps: normalized });
    }
  }, [persistPrefs, start]);

  const hwLockBusyRef = useRef(false);

  const toggleHardwareLock = useCallback(async (kind) => {
    const track = streamRef.current?.getVideoTracks?.()[0];
    if (!track || typeof track.applyConstraints !== "function") return false;
    const isFocus = kind === "focus";
    const capKey = isFocus ? "canLockFocus" : "canLockExposure";
    const lockKey = isFocus ? "focusLocked" : "exposureLocked";
    const otherLockKey = isFocus ? "exposureLocked" : "focusLocked";
    if (!hardwareControls[capKey] || hwLockBusyRef.current) return false;
    const gen = reqGenRef.current;
    const nextLocked = !hardwareControls[lockKey];
    const nextFocusLocked = isFocus ? nextLocked : hardwareControls.focusLocked;
    const nextExposureLocked = isFocus ? hardwareControls.exposureLocked : nextLocked;

    // 保留现有分辨率/帧率/deviceId 约束，并同时携带对焦与曝光两项期望模式，防止 applyConstraints 整套替换清掉既有约束
    const currentConstraints =
      typeof track.getConstraints === "function" ? (track.getConstraints() || {}) : {};
    const { advanced: _ignoredAdvanced, ...preservedTrackConstraints } = currentConstraints;
    const fallbackBase = resolveUsbVideoConstraints({
      deviceId: selectedDeviceRef.current,
      resolution: resolutionPresetRef.current,
      fps: fpsPresetRef.current,
      strict: true,
    }).video;
    const baseConstraints =
      Object.keys(preservedTrackConstraints).length > 0
        ? preservedTrackConstraints
        : fallbackBase;

    const mergedAdvanced = {};
    if (hardwareControls.canLockFocus) {
      mergedAdvanced.focusMode = nextFocusLocked ? "manual" : hardwareControls.focusAutoMode;
    }
    if (hardwareControls.canLockExposure) {
      mergedAdvanced.exposureMode = nextExposureLocked ? "manual" : hardwareControls.exposureAutoMode;
    }

    hwLockBusyRef.current = true;
    try {
      await track.applyConstraints({ ...baseConstraints, advanced: [mergedAdvanced] });
      if (
        !mountedRef.current
        || reqGenRef.current !== gen
        || streamRef.current?.getVideoTracks?.()[0] !== track
      ) {
        return false;
      }
      const latestSettings = typeof track.getSettings === "function" ? (track.getSettings() || {}) : {};
      const reportedMode = isFocus ? latestSettings.focusMode : latestSettings.exposureMode;
      const otherReportedMode = isFocus ? latestSettings.exposureMode : latestSettings.focusMode;
      const driverReportedTarget = typeof reportedMode === "string" && reportedMode.length > 0;
      const driverReportedOther = typeof otherReportedMode === "string" && otherReportedMode.length > 0;
      const refreshed = readTrackHardwareControls(track);
      if (!driverReportedTarget) {
        refreshed[lockKey] = nextLocked;
      }
      if (!driverReportedOther) {
        refreshed[otherLockKey] = hardwareControls[otherLockKey];
      }
      setHardwareControls(refreshed);
      if (driverReportedTarget && refreshed[lockKey] !== nextLocked) {
        setNotice(isFocus ? "当前摄像头驱动不支持手动锁定对焦。" : "当前摄像头驱动不支持手动锁定曝光。");
        return false;
      }
      return true;
    } catch {
      if (
        mountedRef.current
        && reqGenRef.current === gen
        && streamRef.current?.getVideoTracks?.()[0] === track
      ) {
        setNotice(isFocus ? "当前摄像头驱动不支持手动锁定对焦。" : "当前摄像头驱动不支持手动锁定曝光。");
      }
      return false;
    } finally {
      hwLockBusyRef.current = false;
    }
  }, [hardwareControls]);

  const toggleFocusLock = useCallback(() => toggleHardwareLock("focus"), [toggleHardwareLock]);
  const toggleExposureLock = useCallback(() => toggleHardwareLock("exposure"), [toggleHardwareLock]);

  // 切入 USB 标签时主动枚举已授权设备（绝不调用 getUserMedia）；切离时立即停流并作废未完成的枚举（修复 I11）
  useEffect(() => {
    if (active) {
      if (support.supported) {
        void refreshDevices();
      }
      return;
    }
    enumGenRef.current += 1;
    if (statusRef.current === "live" || statusRef.current === "starting") {
      stop();
    }
  }, [active, refreshDevices, stop, support.supported]);

  // 监听设备插拔（USB 源活跃时立刻刷新下拉列表，重插已记设备后自然恢复可选，不自动开流）
  useEffect(() => {
    const md = typeof navigator !== "undefined" ? navigator.mediaDevices : null;
    if (!md || typeof md.addEventListener !== "function") return undefined;
    const handleDeviceChange = () => {
      if (!activeRef.current || !support.supported) return;
      void refreshDevices();
    };
    md.addEventListener("devicechange", handleDeviceChange);
    return () => {
      md.removeEventListener("devicechange", handleDeviceChange);
    };
  }, [refreshDevices, support.supported]);

  // 页面隐藏、离开、桌面收进托盘（moss:window-hidden）与组件卸载时立即停流释放摄像头
  useEffect(() => {
    mountedRef.current = true;
    const stopOnHide = () => {
      const wasActive = statusRef.current === "live" || statusRef.current === "starting";
      if (wasActive) {
        stop({ reasonNotice: "窗口已隐藏，已自动停止本机摄像头预览；需要查看时请重新点击「打开摄像头」。" });
      }
    };
    const onVisibility = () => {
      if (typeof document !== "undefined" && document.hidden) {
        stopOnHide();
      }
    };
    const onPageHide = () => {
      if (statusRef.current === "live" || statusRef.current === "starting") {
        stop();
      }
    };
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onVisibility);
    }
    if (typeof window !== "undefined") {
      window.addEventListener("pagehide", onPageHide);
      window.addEventListener(CAMERA_WINDOW_HIDDEN_EVENT, stopOnHide);
    }
    let disposed = false;
    let unlistenTauri = null;
    const desktopTauri = !isRemote && !isAndroid && isTauriHost();
    if (desktopTauri) {
      if (typeof window?.__TAURI__?.event?.listen === "function") {
        const listenPromise = Promise.resolve()
          .then(() => window.__TAURI__.event.listen(CAMERA_WINDOW_HIDDEN_EVENT, stopOnHide))
          .then((unlisten) => {
            if (disposed) {
              unlisten?.();
              return false;
            }
            unlistenTauri = unlisten;
            hideListenerRef.current = { required: true, ready: true, promise: null };
            return true;
          })
          .catch(() => {
            if (!disposed) {
              hideListenerRef.current = { required: true, ready: false, promise: null };
              if (statusRef.current === "live" || statusRef.current === "starting") {
                stop({ keepError: true });
                setStatusSync("error");
                setError("桌面托盘停流监听初始化失败，已自动停止本机摄像头预览。");
              }
            }
            return false;
          });
        hideListenerRef.current = { required: true, ready: false, promise: listenPromise };
      } else {
        // 桌面 Tauri 宿主缺少 event.listen 接口时 fail-closed 禁止启动（修复 I12）
        hideListenerRef.current = { required: true, ready: false, promise: null };
      }
    } else {
      hideListenerRef.current = { required: false, ready: true, promise: null };
    }
    return () => {
      disposed = true;
      hideListenerRef.current = { required: false, ready: false, promise: null };
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onVisibility);
      }
      if (typeof window !== "undefined") {
        window.removeEventListener("pagehide", onPageHide);
        window.removeEventListener(CAMERA_WINDOW_HIDDEN_EVENT, stopOnHide);
      }
      if (unlistenTauri) unlistenTauri();
      mountedRef.current = false;
      reqGenRef.current += 1;
      enumGenRef.current += 1;
      cancelFpsLoop();
      stopMediaStream(streamRef.current);
      streamRef.current = null;
    };
  }, [cancelFpsLoop, isAndroid, isRemote, setStatusSync, stop]);

  const dismissError = useCallback(() => {
    setError("");
    setNotice("");
    if (statusRef.current === "error") {
      setStatusSync("idle");
    }
  }, [setStatusSync]);

  const syncVideoMetadata = useCallback(() => {
    const videoEl = videoRef.current;
    if (videoEl && videoEl.videoWidth > 0 && videoEl.videoHeight > 0) {
      setResolution({ width: videoEl.videoWidth, height: videoEl.videoHeight });
    }
  }, []);

  return {
    support,
    status,
    isLive: status === "live",
    isStarting: status === "starting",
    devices,
    devicesEnumerated,
    devicesRedacted,
    selectedDeviceId,
    resolutionPreset,
    fpsPreset,
    hardwareControls,
    activeDeviceLabel,
    resolution,
    fps,
    error,
    notice,
    videoRef,
    start,
    stop,
    selectDevice,
    selectResolutionPreset,
    selectFpsPreset,
    toggleFocusLock,
    toggleExposureLock,
    dismissError,
    syncVideoMetadata,
  };
}
