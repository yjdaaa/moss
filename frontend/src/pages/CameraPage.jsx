import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Camera,
  RefreshCw,
  FlipHorizontal2,
  RotateCw,
  Download,
  Trash2,
  ImagePlus,
  Radio,
  Play,
  Pause,
  Square,
  AlertTriangle,
  Sparkles,
  ArrowUpRight,
  Video,
  Wifi,
  Lock,
  ChevronDown,
  ChevronUp,
  X,
  Crosshair,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { createPollRunner } from "../pollGuard.js";
import { offerDrawReference } from "../drawReference.js";
import { exportFile } from "../saveFile.js";
import { voiceApi } from "../voiceApi.js";
import { requestVoiceGoto } from "../voiceFocus.js";
import { formatBytes, voiceErrorText } from "../voiceState.js";
import {
  captureBlobReferenceDataUrl,
  captureVideoReferenceDataUrl,
  exportBlobFramePng,
  exportImageFramePng,
  exportVideoFramePng,
} from "../cameraFrame.js";
import { useUsbCamera } from "../useUsbCamera.js";
import { useMjpegCamera } from "../useMjpegCamera.js";
import {
  CAMERA_AUTO_GAP_MS,
  CAMERA_AUTO_INTERVAL_MS,
  CAMERA_FPS_WINDOW,
  CAMERA_FRAME_POLL_MS,
  CAMERA_SOURCE_MJPEG,
  CAMERA_SOURCE_USB,
  CAMERA_SOURCE_XIAOZHI,
  CAMERA_STATUS_POLL_MS,
  CAMERA_VIEW_PREFS_V2_KEY,
  CAMERA_WINDOW_HIDDEN_EVENT,
  MJPEG_QUICK_PRESETS,
  USB_FPS_PRESETS,
  USB_RESOLUTION_PRESETS,
  applyMjpegQuickPreset,
  availableCameraSources,
  cameraDevicesView,
  cameraDownloadFilename,
  cameraEffectiveCaptureState,
  cameraFpsView,
  cameraFrameSourceView,
  cameraTransformValue,
  mjpegCapabilitiesView,
  normalizeSourceViewPrefs,
  resolveInitialCameraSource,
  shouldAutoCaptureNext,
} from "../cameraState.js";

const LEGACY_VIEW_PREFS_KEY = "moss_camera_view_prefs";
const SOURCE_PREF_KEY = "moss_camera_source_v1";
const DEFAULT_VIEW_PREFS = Object.freeze({ mirror: false, flip180: false });
const OVERLAY_MODES = ["off", "crosshair", "grid"];
const OVERLAY_LABELS = { off: "辅助线", crosshair: "十字线", grid: "九宫格" };
const ZOOM_MIN = 1;
const ZOOM_MAX = 4;
const ZOOM_STEP = 0.25;
const DEFAULT_ZOOM_STATE = Object.freeze({ scale: 1, x: 0, y: 0 });
const TONE_CLASS = {
  ok: "ob-pill--ok",
  info: "ob-pill--info",
  warn: "ob-pill--warn",
  bad: "ob-pill--bad",
  off: "ob-pill--off",
};

function readAllViewPrefs() {
  try {
    const rawV2 = globalThis.localStorage?.getItem(CAMERA_VIEW_PREFS_V2_KEY);
    const rawLegacy = globalThis.localStorage?.getItem(LEGACY_VIEW_PREFS_KEY);
    return normalizeSourceViewPrefs(
      rawV2 ? JSON.parse(rawV2) : null,
      rawLegacy ? JSON.parse(rawLegacy) : null,
    );
  } catch {
    return normalizeSourceViewPrefs(null, null);
  }
}

function writeAllViewPrefs(next) {
  try {
    globalThis.localStorage?.setItem(CAMERA_VIEW_PREFS_V2_KEY, JSON.stringify(next));
  } catch {
    // 存储受限时仅在当前会话生效
  }
}

function readSavedSource() {
  try {
    const raw = globalThis.localStorage?.getItem(SOURCE_PREF_KEY);
    return raw === CAMERA_SOURCE_USB || raw === CAMERA_SOURCE_MJPEG || raw === CAMERA_SOURCE_XIAOZHI
      ? raw
      : "";
  } catch {
    return "";
  }
}

function writeSavedSource(next) {
  try {
    globalThis.localStorage?.setItem(SOURCE_PREF_KEY, next);
  } catch {
    // 存储受限时仅在当前会话生效
  }
}

function formatCaptureTime(seconds) {
  if (!seconds) return "—";
  return new Date(seconds * 1000).toLocaleTimeString("zh-CN", {
    hour12: false,
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

/**
 * 画面淡入切换（2026-11-09）：新图先在后台解码好再叠在旧图上淡入，换帧不闪不跳。
 * 最上面一层带 `#camera-frame-img`；淡入结束后只留这一层。
 */
function CameraFrame({ src, alt, transform }) {
  const [layers, setLayers] = useState(() => (src ? [{ src, key: 0 }] : []));
  const keyRef = useRef(0);
  useEffect(() => {
    if (!src) {
      setLayers([]);
      return undefined;
    }
    let cancelled = false;
    const show = () => {
      if (cancelled) return;
      const reducedMotion = Boolean(globalThis.window?.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches);
      setLayers((prev) => {
        if (prev.length && prev[prev.length - 1].src === src) return prev;
        keyRef.current += 1;
        return reducedMotion ? [{ src, key: keyRef.current }] : [...prev.slice(-1), { src, key: keyRef.current }];
      });
    };
    const img = new Image();
    img.src = src;
    if (typeof img.decode === "function") img.decode().then(show, show);
    else show();
    return () => {
      cancelled = true;
    };
  }, [src]);
  if (!layers.length) return null;
  const front = layers[layers.length - 1];
  return (
    <div className="camera-frame-stack">
      {layers.map((layer) => {
        const isFront = layer.key === front.key;
        return (
          <img
            key={layer.key}
            id={isFront ? "camera-frame-img" : undefined}
            src={layer.src}
            alt={isFront ? alt : ""}
            aria-hidden={isFront ? undefined : "true"}
            className={`camera-frame-img${isFront && layers.length > 1 ? " is-entering" : ""}`}
            style={transform ? { transform } : undefined}
            onAnimationEnd={isFront ? () => setLayers((prev) => prev.slice(-1)) : undefined}
          />
        );
      })}
    </div>
  );
}

const SOURCE_TAB_META = {
  [CAMERA_SOURCE_USB]: {
    id: "camera-source-usb",
    panelId: "camera-source-panel-usb",
    label: "本机摄像头",
    Icon: Video,
  },
  [CAMERA_SOURCE_MJPEG]: {
    id: "camera-source-mjpeg",
    panelId: "camera-source-panel-mjpeg",
    label: "局域网视频",
    Icon: Wifi,
  },
  [CAMERA_SOURCE_XIAOZHI]: {
    id: "camera-source-xiaozhi",
    panelId: "camera-source-panel-xiaozhi",
    label: "小智抓拍",
    Icon: Camera,
  },
};

export function CameraPage({
  onNavigate,
  voiceMode = null,
  isDesktop = undefined,
  hasXiaozhi = true,
  isRemote = false,
  isAndroid = false,
}) {
  const effectiveDesktop = isDesktop === undefined ? Boolean(hasXiaozhi && !isRemote) : Boolean(isDesktop && !isRemote);
  const effectiveHasXiaozhi = Boolean(hasXiaozhi && !isRemote);
  const usbTabAvailable = effectiveDesktop || (!isRemote && !isAndroid);
  const mjpegCaps = useMemo(
    () => mjpegCapabilitiesView({ desktop: effectiveDesktop, remote: isRemote }),
    [effectiveDesktop, isRemote],
  );
  const availableSources = useMemo(
    () =>
      availableCameraSources({
        usbSupported: usbTabAvailable,
        mjpegAvailable: mjpegCaps.available,
        hasXiaozhi: effectiveHasXiaozhi,
      }),
    [usbTabAvailable, mjpegCaps.available, effectiveHasXiaozhi],
  );
  const showSourceTabs = availableSources.length > 1;

  const [source, setSource] = useState(() =>
    resolveInitialCameraSource({
      savedSource: readSavedSource(),
      hasXiaozhi: effectiveHasXiaozhi,
      usbSupported: usbTabAvailable,
      mjpegAvailable: mjpegCaps.available,
    }),
  );
  const effectiveSource = availableSources.includes(source)
    ? source
    : (availableSources[0] || CAMERA_SOURCE_USB);
  const isUsbSource = effectiveSource === CAMERA_SOURCE_USB;
  const isMjpegSource = effectiveSource === CAMERA_SOURCE_MJPEG;
  const isXiaozhiSource = effectiveSource === CAMERA_SOURCE_XIAOZHI;

  const [builtinStatus, setBuiltinStatus] = useState(null);
  const [statusError, setStatusError] = useState("");
  const [selectedDeviceId, setSelectedDeviceId] = useState("");
  const [frame, setFrame] = useState(null);
  const [frameMeta, setFrameMeta] = useState(null);
  const [capturing, setCapturing] = useState(false);
  const [autoRefresh, setAutoRefresh] = useState(false);
  const [actionError, setActionError] = useState("");
  const [startingServer, setStartingServer] = useState(false);
  const [savingFrame, setSavingFrame] = useState(false);
  const [allViewPrefs, setAllViewPrefs] = useState(() => readAllViewPrefs());
  const viewPrefs = allViewPrefs[effectiveSource] || DEFAULT_VIEW_PREFS;
  const [overlayMode, setOverlayMode] = useState("off");
  const [zoomState, setZoomState] = useState(DEFAULT_ZOOM_STATE);
  const [isPanning, setIsPanning] = useState(false);
  const viewportRef = useRef(null);
  const dragPanRef = useRef(null);
  const mjpegUrlInputRef = useRef(null);
  const [fpsView, setFpsView] = useState(null);
  const [pageVisible, setPageVisible] = useState(() => (typeof document === "undefined" ? true : !document.hidden));
  const arrivalsRef = useRef([]);

  // 局域网 MJPEG 表单受控状态（仅桌面主窗口可编辑；凭据保存后立即清空密码输入，地址变更清未存凭据）
  const [mjpegUrlInput, setMjpegUrlInput] = useState("");
  const [mjpegAuthOpen, setMjpegAuthOpen] = useState(false);
  const [mjpegCredMode, setMjpegCredMode] = useState("clear"); // keep | set | clear | corrupt
  const [mjpegUsername, setMjpegUsername] = useState("");
  const [mjpegPassword, setMjpegPassword] = useState("");
  const mjpegCredUrlRef = useRef("");
  const syncedMjpegRevRef = useRef(null);

  const mountedRef = useRef(true);
  const selectedDeviceRef = useRef("");
  const frameSeqRef = useRef(null);
  const lastCaptureTriggeredAtRef = useRef(0);
  const captureReqIdRef = useRef(0);
  const activeFramePollRef = useRef(null);
  const dismissedErrorSeqRef = useRef(null);

  const usb = useUsbCamera({
    active: isUsbSource,
    isRemote,
    isAndroid,
  });

  const mjpeg = useMjpegCamera({
    active: isMjpegSource,
    isDesktop: effectiveDesktop,
    isRemote,
  });

  useEffect(() => {
    if (!mjpeg.settings) return;
    if (syncedMjpegRevRef.current === mjpeg.settings.revision) return;
    syncedMjpegRevRef.current = mjpeg.settings.revision;
    setMjpegUrlInput(mjpeg.settings.url || "");
    // 修复 I6：凭据损坏时进入显式 corrupt 态，禁止普通保存静默降级为匿名
    setMjpegCredMode(
      mjpeg.settings.corrupted
        ? "corrupt"
        : mjpeg.settings.has_credentials
          ? "keep"
          : "clear",
    );
    setMjpegUsername("");
    setMjpegPassword("");
    mjpegCredUrlRef.current = "";
    setMjpegAuthOpen(false);
  }, [mjpeg.settings]);

  useEffect(() => {
    mountedRef.current = true;
    const onVisibility = () => {
      setPageVisible(!document.hidden);
    };
    const onWindowHidden = () => {
      setAutoRefresh(false);
    };
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener(CAMERA_WINDOW_HIDDEN_EVENT, onWindowHidden);
    let disposed = false;
    let unlistenTauri = null;
    if (window.__TAURI__?.event?.listen) {
      window.__TAURI__.event
        .listen(CAMERA_WINDOW_HIDDEN_EVENT, onWindowHidden)
        .then((unlisten) => {
          if (disposed) unlisten();
          else unlistenTauri = unlisten;
        })
        .catch(() => {
          if (!disposed) setAutoRefresh(false);
        });
    }
    return () => {
      disposed = true;
      mountedRef.current = false;
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener(CAMERA_WINDOW_HIDDEN_EVENT, onWindowHidden);
      if (unlistenTauri) unlistenTauri();
    };
  }, []);

  const handleSelectSource = useCallback((nextSource) => {
    if (!availableSources.includes(nextSource)) return;
    if (nextSource === effectiveSource) return;
    setActionError("");
    if (effectiveSource === CAMERA_SOURCE_XIAOZHI) {
      captureReqIdRef.current += 1;
      activeFramePollRef.current?.invalidate?.();
      setCapturing(false);
      setAutoRefresh(false);
    }
    if (effectiveSource === CAMERA_SOURCE_USB) {
      usb.stop();
    }
    if (effectiveSource === CAMERA_SOURCE_MJPEG) {
      mjpeg.stop();
    }
    setSource(nextSource);
    writeSavedSource(nextSource);
  }, [availableSources, effectiveSource, usb, mjpeg]);

  const handleSourceTabKeyDown = useCallback((event, currentTab) => {
    if (availableSources.length <= 1) return;
    const index = availableSources.indexOf(currentTab);
    if (index < 0) return;
    let nextIndex = -1;
    if (event.key === "ArrowRight") {
      nextIndex = (index + 1) % availableSources.length;
    } else if (event.key === "ArrowLeft") {
      nextIndex = (index - 1 + availableSources.length) % availableSources.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = availableSources.length - 1;
    }
    if (nextIndex < 0) return;
    event.preventDefault();
    const targetId = SOURCE_TAB_META[availableSources[nextIndex]]?.id;
    if (targetId) document.getElementById(targetId)?.focus();
  }, [availableSources]);

  const selectedUsbInList = Boolean(
    usb.selectedDeviceId && usb.devices.some((dev) => dev.deviceId === usb.selectedDeviceId),
  );
  const selectedUsbDeviceMissing = Boolean(
    usb.selectedDeviceId
    && usb.devicesEnumerated
    && !usb.devicesRedacted
    && !selectedUsbInList,
  );
  const selectedUsbDevicePending = Boolean(
    usb.selectedDeviceId
    && (!usb.devicesEnumerated || usb.devicesRedacted)
    && !selectedUsbInList,
  );

  const view = useMemo(() => cameraDevicesView(builtinStatus), [builtinStatus]);
  const isOfficialMode = voiceMode === "official" || view.linkMode === "official";
  const effectiveLinkMode = isOfficialMode ? "official" : view.linkMode;

  useEffect(() => {
    if (isOfficialMode) {
      captureReqIdRef.current += 1;
      activeFramePollRef.current?.invalidate?.();
      frameSeqRef.current = null;
      setCapturing(false);
      setAutoRefresh(false);
      setFrame(null);
      setFrameMeta(null);
      setActionError("");
      arrivalsRef.current = [];
      setFpsView(null);
    }
  }, [isOfficialMode]);

  useEffect(() => {
    if (!view.devices.length) {
      if (selectedDeviceId !== "") setSelectedDeviceId("");
      return;
    }
    const stillExists = view.devices.some((d) => d.deviceId === selectedDeviceId);
    if (!selectedDeviceId || !stillExists) {
      setSelectedDeviceId(view.defaultDeviceId);
    }
  }, [view.devices, view.defaultDeviceId, selectedDeviceId]);

  const activeDevice = useMemo(
    () => view.devices.find((d) => d.deviceId === selectedDeviceId) || null,
    [view.devices, selectedDeviceId],
  );

  // 切换目标设备时重置画面与自动刷新，绝不静默触发另一台设备的摄像头
  useEffect(() => {
    selectedDeviceRef.current = selectedDeviceId;
    captureReqIdRef.current += 1;
    activeFramePollRef.current?.invalidate?.();
    frameSeqRef.current = null;
    dismissedErrorSeqRef.current = null;
    setCapturing(false);
    setFrame(null);
    setFrameMeta(null);
    setActionError("");
    setAutoRefresh(false);
    arrivalsRef.current = [];
    setFpsView(null);
  }, [selectedDeviceId]);

  // 帧率只统计这一段连续刷新
  useEffect(() => {
    arrivalsRef.current = [];
    setFpsView(null);
  }, [autoRefresh]);

  // 仅选中「小智抓拍」时才轮询内置语音状态，避免使用本机 USB 摄像头时做多余轮询
  useEffect(() => {
    if (!hasXiaozhi || !isXiaozhiSource || !pageVisible) return undefined;
    const pollStatus = createPollRunner(async (isCurrent) => {
      try {
        const next = await voiceApi.builtinStatus();
        if (mountedRef.current && isCurrent()) {
          setBuiltinStatus(next);
          setStatusError("");
        }
      } catch (err) {
        if (mountedRef.current && isCurrent()) {
          setStatusError(voiceErrorText(err));
        }
      }
    });
    void pollStatus();
    const timer = setInterval(() => {
      void pollStatus();
    }, CAMERA_STATUS_POLL_MS);
    return () => {
      pollStatus.invalidate();
      clearInterval(timer);
    };
  }, [hasXiaozhi, isXiaozhiSource, pageVisible]);

  const isWaitingFrame = Boolean(capturing || frameMeta?.pending);

  useEffect(() => {
    if (!hasXiaozhi || !isXiaozhiSource || !selectedDeviceId || !pageVisible || isOfficialMode) {
      activeFramePollRef.current = null;
      return undefined;
    }
    const targetId = selectedDeviceId;
    const pollFrame = createPollRunner(async (isCurrent) => {
      try {
        const afterSeq = frameSeqRef.current;
        const next = await voiceApi.deviceRequest(
          targetId,
          "camera_frame",
          afterSeq != null ? { after_seq: afterSeq } : undefined,
        );
        if (!mountedRef.current || !isCurrent() || selectedDeviceRef.current !== targetId) {
          return;
        }
        const rawError = next?.last_error || null;
        const errorSeq = next?.error_seq ?? null;
        const nextError =
          rawError && errorSeq != null && errorSeq === dismissedErrorSeqRef.current
            ? null
            : rawError;
        if (nextError) {
          setAutoRefresh(false);
        }
        const nextMeta = {
          running: Boolean(next?.running),
          online: Boolean(next?.online),
          session_state: next?.session_state || null,
          has_camera_tool: next?.has_camera_tool ?? null,
          pending: Boolean(next?.pending),
          last_error: nextError,
          error_seq: errorSeq,
        };
        setFrameMeta((prev) =>
          prev
          && prev.running === nextMeta.running
          && prev.online === nextMeta.online
          && prev.session_state === nextMeta.session_state
          && prev.has_camera_tool === nextMeta.has_camera_tool
          && prev.pending === nextMeta.pending
          && prev.last_error === nextMeta.last_error
          && prev.error_seq === nextMeta.error_seq
            ? prev
            : nextMeta,
        );
        if (!next?.unchanged) {
          if (next?.frame) {
            if (autoRefresh && frameSeqRef.current !== next.frame.seq) {
              arrivalsRef.current = [...arrivalsRef.current, Date.now()].slice(-CAMERA_FPS_WINDOW);
              setFpsView(cameraFpsView(arrivalsRef.current));
            }
            frameSeqRef.current = next.frame.seq;
            setFrame(next.frame);
          } else {
            frameSeqRef.current = null;
            setFrame(null);
          }
        }
      } catch (err) {
        if (mountedRef.current && isCurrent() && selectedDeviceRef.current === targetId) {
          setActionError(voiceErrorText(err));
        }
      }
    });
    activeFramePollRef.current = pollFrame;
    void pollFrame();
    const intervalMs = isWaitingFrame || autoRefresh ? CAMERA_FRAME_POLL_MS : 1500;
    const timer = setInterval(() => {
      void pollFrame();
    }, intervalMs);
    return () => {
      pollFrame.invalidate();
      if (activeFramePollRef.current === pollFrame) {
        activeFramePollRef.current = null;
      }
      clearInterval(timer);
    };
  }, [hasXiaozhi, isXiaozhiSource, selectedDeviceId, isWaitingFrame, autoRefresh, pageVisible, isOfficialMode]);

  const triggerCapture = useCallback(
    async ({ silent = false } = {}) => {
      const targetId = selectedDeviceRef.current;
      if (!targetId) return false;
      const reqId = captureReqIdRef.current + 1;
      captureReqIdRef.current = reqId;
      activeFramePollRef.current?.invalidate?.();
      setCapturing(true);
      if (!silent) setActionError("");
      lastCaptureTriggeredAtRef.current = Date.now();
      try {
        await voiceApi.deviceRequest(targetId, "capture_photo");
        if (
          mountedRef.current &&
          selectedDeviceRef.current === targetId &&
          captureReqIdRef.current === reqId
        ) {
          setFrameMeta((prev) => ({ ...(prev || {}), pending: true, last_error: null }));
          if (!activeFramePollRef.current?.isPending?.()) {
            void activeFramePollRef.current?.();
          }
        }
        return true;
      } catch (err) {
        if (
          mountedRef.current &&
          selectedDeviceRef.current === targetId &&
          captureReqIdRef.current === reqId
        ) {
          setActionError(voiceErrorText(err));
          setAutoRefresh(false);
        }
        return false;
      } finally {
        if (mountedRef.current && captureReqIdRef.current === reqId) {
          setCapturing(false);
        }
      }
    },
    [],
  );

  const captureState = useMemo(
    () =>
      cameraEffectiveCaptureState({
        linkMode: effectiveLinkMode,
        running: view.running,
        device: activeDevice,
        frameView: frameMeta,
      }),
    [effectiveLinkMode, view.running, activeDevice, frameMeta],
  );

  const autoGate = useMemo(
    () =>
      shouldAutoCaptureNext({
        autoEnabled: autoRefresh,
        device: activeDevice,
        frameView: frameMeta,
        linkMode: effectiveLinkMode,
        captureState,
      }),
    [autoRefresh, activeDevice, frameMeta, effectiveLinkMode, captureState],
  );

  // 串行自动刷新：上一帧完成且满间隔、窗口可见且小智空闲时才触发下一帧（收进系统托盘时自动停拍省电）
  useEffect(() => {
    if (!hasXiaozhi || !isXiaozhiSource || !autoRefresh || !pageVisible || isOfficialMode || !autoGate.allow || capturing) {
      return undefined;
    }
    const elapsed = Date.now() - lastCaptureTriggeredAtRef.current;
    const waitMs = Math.max(CAMERA_AUTO_GAP_MS, CAMERA_AUTO_INTERVAL_MS - elapsed);
    const timer = setTimeout(() => {
      if (mountedRef.current && !document.hidden) {
        void triggerCapture({ silent: true });
      }
    }, waitMs);
    return () => clearTimeout(timer);
  }, [hasXiaozhi, isXiaozhiSource, autoRefresh, pageVisible, isOfficialMode, autoGate.allow, capturing, frame?.seq, triggerCapture]);

  const handleToggleAuto = useCallback(() => {
    if (autoRefresh) {
      setAutoRefresh(false);
      return;
    }
    dismissedErrorSeqRef.current = frameMeta?.error_seq ?? null;
    lastCaptureTriggeredAtRef.current = 0;
    setActionError("");
    setFrameMeta((meta) => (meta ? { ...meta, last_error: null } : meta));
    setAutoRefresh(true);
  }, [autoRefresh, frameMeta?.error_seq]);

  const handleDismissError = useCallback(() => {
    if (isUsbSource) {
      setActionError("");
      usb.dismissError();
      return;
    }
    if (isMjpegSource) {
      setActionError("");
      mjpeg.dismissError();
      return;
    }
    dismissedErrorSeqRef.current = frameMeta?.error_seq ?? dismissedErrorSeqRef.current;
    setActionError("");
    setStatusError("");
    setFrameMeta((prev) => (prev ? { ...prev, last_error: null } : prev));
  }, [isUsbSource, isMjpegSource, usb, mjpeg, frameMeta?.error_seq]);

  const hasExportableFrame = isUsbSource
    ? usb.isLive
    : isMjpegSource
      ? (mjpeg.isStreaming && mjpeg.hasFrame)
      : Boolean(frame?.data_url);

  const handleDownloadFrame = useCallback(async () => {
    if (!hasExportableFrame || savingFrame) return;
    setSavingFrame(true);
    setActionError("");
    try {
      if (isUsbSource) {
        const { blob } = await exportVideoFramePng(usb.videoRef.current, viewPrefs);
        const filename = cameraDownloadFilename(null, usb.activeDeviceLabel || "本机摄像头", "image/png");
        await exportFile(blob, filename, "摄像头照片");
      } else if (isMjpegSource) {
        const { blob } = await exportBlobFramePng(mjpeg.latestBlobRef.current, viewPrefs);
        const filename = cameraDownloadFilename(null, "局域网摄像头", "image/png");
        await exportFile(blob, filename, "摄像头照片");
      } else {
        const blob = await exportImageFramePng(frame, viewPrefs);
        if (!blob) return;
        const filename = cameraDownloadFilename(frame, activeDevice?.title || "", "image/png");
        await exportFile(blob, filename, "摄像头照片");
      }
    } catch (err) {
      if (mountedRef.current) {
        setActionError(voiceErrorText(err));
      }
    } finally {
      if (mountedRef.current) {
        setSavingFrame(false);
      }
    }
  }, [
    hasExportableFrame,
    savingFrame,
    isUsbSource,
    isMjpegSource,
    usb.videoRef,
    usb.activeDeviceLabel,
    mjpeg.latestBlobRef,
    viewPrefs,
    frame,
    activeDevice?.title,
  ]);

  const handleOfferDrawReference = useCallback(async () => {
    if (!onNavigate || !hasExportableFrame || savingFrame) return;
    setSavingFrame(true);
    setActionError("");
    try {
      if (isUsbSource) {
        const captured = await captureVideoReferenceDataUrl(usb.videoRef.current);
        if (!mountedRef.current) return;
        offerDrawReference({
          dataUrl: captured.dataUrl,
          width: captured.width,
          height: captured.height,
          mirror: Boolean(viewPrefs.mirror),
          flip180: Boolean(viewPrefs.flip180),
          device: usb.activeDeviceLabel || "本机摄像头",
          temporary: true,
        });
      } else if (isMjpegSource) {
        const captured = await captureBlobReferenceDataUrl(
          mjpeg.latestBlobRef.current,
          mjpeg.resolution,
        );
        if (!mountedRef.current) return;
        offerDrawReference({
          dataUrl: captured.dataUrl,
          width: captured.width,
          height: captured.height,
          mirror: Boolean(viewPrefs.mirror),
          flip180: Boolean(viewPrefs.flip180),
          device: "局域网摄像头",
          temporary: true,
        });
      } else {
        offerDrawReference({
          dataUrl: frame.data_url,
          width: Number(frame.width) || 0,
          height: Number(frame.height) || 0,
          mirror: Boolean(viewPrefs.mirror),
          flip180: Boolean(viewPrefs.flip180),
          device: activeDevice?.title || "",
        });
      }
      onNavigate("/draw");
    } catch (err) {
      if (mountedRef.current) {
        setActionError(voiceErrorText(err));
      }
    } finally {
      if (mountedRef.current) {
        setSavingFrame(false);
      }
    }
  }, [
    onNavigate,
    hasExportableFrame,
    savingFrame,
    isUsbSource,
    isMjpegSource,
    usb.videoRef,
    usb.activeDeviceLabel,
    mjpeg.latestBlobRef,
    mjpeg.resolution,
    viewPrefs.mirror,
    viewPrefs.flip180,
    frame,
    activeDevice?.title,
  ]);

  const handleClearFrame = useCallback(async () => {
    const targetId = selectedDeviceRef.current;
    if (!targetId) return;
    captureReqIdRef.current += 1;
    activeFramePollRef.current?.invalidate?.();
    dismissedErrorSeqRef.current = null;
    setCapturing(false);
    setAutoRefresh(false);
    setActionError("");
    setFrameMeta((prev) => (prev ? { ...prev, pending: false, last_error: null, error_seq: null } : null));
    try {
      await voiceApi.deviceRequest(targetId, "clear_camera_frame");
      if (mountedRef.current && selectedDeviceRef.current === targetId) {
        activeFramePollRef.current?.invalidate?.();
        frameSeqRef.current = null;
        setFrame(null);
        setFrameMeta((prev) =>
          prev ? { ...prev, pending: false, last_error: null, error_seq: null } : null,
        );
      }
    } catch (err) {
      if (mountedRef.current && selectedDeviceRef.current === targetId) {
        setActionError(voiceErrorText(err));
      }
    }
  }, []);

  const clampZoomPan = useCallback((x, y, scale) => {
    if (scale <= ZOOM_MIN) return { x: 0, y: 0 };
    const rect = viewportRef.current?.getBoundingClientRect();
    const maxX = rect ? ((scale - 1) * rect.width) / 2 : 0;
    const maxY = rect ? ((scale - 1) * rect.height) / 2 : 0;
    return {
      x: Math.max(-maxX, Math.min(maxX, x)),
      y: Math.max(-maxY, Math.min(maxY, y)),
    };
  }, []);

  const adjustZoom = useCallback((delta) => {
    setZoomState((prev) => {
      const nextScale = Math.max(ZOOM_MIN, Math.min(ZOOM_MAX, Math.round((prev.scale + delta) * 100) / 100));
      if (nextScale === prev.scale) return prev;
      const ratio = prev.scale > 0 ? nextScale / prev.scale : 1;
      const nextPan = clampZoomPan(prev.x * ratio, prev.y * ratio, nextScale);
      return { scale: nextScale, ...nextPan };
    });
  }, [clampZoomPan]);

  const resetZoom = useCallback(() => {
    dragPanRef.current = null;
    setIsPanning(false);
    setZoomState(DEFAULT_ZOOM_STATE);
  }, []);

  useEffect(() => {
    resetZoom();
  }, [effectiveSource, resetZoom]);

  useEffect(() => {
    if (!hasExportableFrame) {
      resetZoom();
    }
  }, [hasExportableFrame, resetZoom]);

  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return undefined;
    const onWheel = (event) => {
      if (!hasExportableFrame) return;
      event.preventDefault();
      adjustZoom(event.deltaY < 0 ? ZOOM_STEP : -ZOOM_STEP);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [adjustZoom, hasExportableFrame]);

  const handleViewportPointerDown = useCallback((event) => {
    if (!hasExportableFrame || zoomState.scale <= ZOOM_MIN || event.button !== 0) return;
    dragPanRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      originX: zoomState.x,
      originY: zoomState.y,
    };
    setIsPanning(true);
    event.currentTarget.setPointerCapture?.(event.pointerId);
  }, [hasExportableFrame, zoomState.scale, zoomState.x, zoomState.y]);

  const handleViewportPointerMove = useCallback((event) => {
    const drag = dragPanRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    if (event.buttons === 0) {
      dragPanRef.current = null;
      setIsPanning(false);
      return;
    }
    setZoomState((prev) => ({
      scale: prev.scale,
      ...clampZoomPan(
        drag.originX + (event.clientX - drag.startX),
        drag.originY + (event.clientY - drag.startY),
        prev.scale,
      ),
    }));
  }, [clampZoomPan]);

  const handleViewportPointerEnd = useCallback((event) => {
    if (dragPanRef.current?.pointerId !== event.pointerId) return;
    dragPanRef.current = null;
    setIsPanning(false);
  }, []);

  const cycleOverlayMode = useCallback(() => {
    setOverlayMode((prev) => OVERLAY_MODES[(OVERLAY_MODES.indexOf(prev) + 1) % OVERLAY_MODES.length]);
  }, []);

  const handleStartBuiltin = useCallback(async () => {
    setStartingServer(true);
    setActionError("");
    try {
      const next = await voiceApi.builtinStart();
      if (mountedRef.current) {
        setBuiltinStatus(next);
      }
    } catch (err) {
      if (mountedRef.current) {
        setActionError(voiceErrorText(err));
      }
    } finally {
      if (mountedRef.current) {
        setStartingServer(false);
      }
    }
  }, []);

  const updateViewPref = useCallback((key) => {
    setAllViewPrefs((prev) => {
      const current = prev[effectiveSource] || { mirror: false, flip180: false };
      const next = {
        ...prev,
        [effectiveSource]: { ...current, [key]: !current[key] },
      };
      writeAllViewPrefs(next);
      return next;
    });
  }, [effectiveSource]);

  const sourceBadge = cameraFrameSourceView(frame);
  const imgTransform = cameraTransformValue(viewPrefs);
  const displayError = isUsbSource
    ? (actionError || usb.error)
    : isMjpegSource
      ? (actionError || mjpeg.error)
      : (actionError || frameMeta?.last_error || statusError);
  const effectiveCanCapture = captureState.canCapture;
  const disabledHint = captureState.disabledReason;

  const trimmedMjpegUrl = mjpegUrlInput.trim();
  const mjpegIsHttpsUrl = /^https:\/\//i.test(trimmedMjpegUrl);
  const mjpegHasSavedCreds = Boolean(mjpeg.settings?.has_credentials);
  const mjpegUrlChanged = trimmedMjpegUrl !== (mjpeg.settings?.url || "");
  const mjpegCorrupted = Boolean(mjpeg.settings?.corrupted);
  const mjpegCorruptUnresolved = Boolean(mjpegCorrupted && mjpegCredMode === "corrupt");
  const mjpegDirty = Boolean(
    mjpegCaps.canConfigure && (
      mjpegUrlChanged
      || mjpegCredMode === "set"
      || (mjpegCredMode === "clear" && (mjpegHasSavedCreds || mjpegCorrupted))
    ),
  );
  const mjpegBusy = mjpeg.isConnecting || mjpeg.isStreaming || mjpeg.isReconnecting;
  const mjpegCanConnect = mjpegCaps.canWatchShare
    ? true
    : Boolean(mjpeg.settings?.configured && !mjpegCorrupted && !mjpegDirty && !mjpeg.savingSettings);

  const { setShareLan: setMjpegShareLan, cancelAutoReconnect: cancelMjpegAutoReconnect } = mjpeg;
  const handleMjpegUrlChange = useCallback((value) => {
    setMjpegUrlInput(value);
    // 地址变化时立刻清空任何未保存账号密码并退出 set 态，同时清掉待使用手机分享授权与挂起自动重连（修复 B2 / B3）
    setMjpegUsername("");
    setMjpegPassword("");
    mjpegCredUrlRef.current = "";
    setMjpegShareLan(false);
    cancelMjpegAutoReconnect();
    const trimmed = value.trim();
    const savedUrl = mjpeg.settings?.url || "";
    const isHttps = /^https:\/\//i.test(trimmed);
    if (!isHttps) {
      setMjpegCredMode("clear");
      setMjpegAuthOpen(false);
      return;
    }
    if (trimmed !== savedUrl) {
      setMjpegCredMode("clear");
      return;
    }
    if (mjpegCorrupted) {
      setMjpegCredMode("corrupt");
    } else if (mjpegHasSavedCreds) {
      setMjpegCredMode("keep");
    } else {
      setMjpegCredMode("clear");
    }
  }, [setMjpegShareLan, cancelMjpegAutoReconnect, mjpeg.settings?.url, mjpegCorrupted, mjpegHasSavedCreds]);

  const handleApplyMjpegPreset = useCallback((preset) => {
    const nextUrl = applyMjpegQuickPreset(mjpegUrlInput, preset);
    handleMjpegUrlChange(nextUrl);
    const placeholder = "<device-ip>";
    const idx = nextUrl.indexOf(placeholder);
    if (idx >= 0) {
      setTimeout(() => {
        const inputEl = mjpegUrlInputRef.current;
        if (!inputEl) return;
        inputEl.focus();
        inputEl.setSelectionRange?.(idx, idx + placeholder.length);
      }, 0);
    }
  }, [handleMjpegUrlChange, mjpegUrlInput]);

  const saveMjpegFormConfig = useCallback(async () => {
    setActionError("");
    if (mjpegCredMode === "corrupt") {
      setActionError("已保存的摄像头凭据已损坏，请先显式选择「重新填写凭据」或「改用匿名保存」，或点击「清除配置」。");
      return null;
    }
    let credentials;
    if (mjpegCredMode === "set") {
      if (mjpegCredUrlRef.current !== trimmedMjpegUrl) {
        setMjpegUsername("");
        setMjpegPassword("");
        mjpegCredUrlRef.current = "";
        setMjpegCredMode(
          mjpegCorrupted && !mjpegUrlChanged
            ? "corrupt"
            : mjpegHasSavedCreds && !mjpegUrlChanged
              ? "keep"
              : "clear",
        );
        setActionError("视频地址已变更，为防止凭据错发给其他设备，请重新输入新地址的账号密码。");
        return null;
      }
      credentials = { action: "set", username: mjpegUsername, password: mjpegPassword };
    } else if (mjpegCredMode === "clear") {
      credentials = { action: "clear" };
    } else {
      credentials = { action: "keep" };
    }
    const saved = await mjpeg.saveConfig({
      url: mjpegUrlInput,
      credentials,
    });
    if (saved && mountedRef.current) {
      syncedMjpegRevRef.current = saved.revision;
      setMjpegUrlInput(saved.url || "");
      setMjpegCredMode(saved.corrupted ? "corrupt" : saved.has_credentials ? "keep" : "clear");
      setMjpegUsername("");
      setMjpegPassword("");
      mjpegCredUrlRef.current = "";
      setMjpegAuthOpen(false);
    }
    return saved;
  }, [
    mjpeg,
    mjpegUrlInput,
    trimmedMjpegUrl,
    mjpegCredMode,
    mjpegUsername,
    mjpegPassword,
    mjpegCorrupted,
    mjpegHasSavedCreds,
    mjpegUrlChanged,
  ]);

  const handleSaveMjpegSettings = useCallback(async (event) => {
    event.preventDefault();
    await saveMjpegFormConfig();
  }, [saveMjpegFormConfig]);

  const handleSaveAndConnectMjpeg = useCallback(async () => {
    const saved = await saveMjpegFormConfig();
    if (saved && mountedRef.current) {
      await mjpeg.connect({ settingsOverride: saved });
    }
  }, [mjpeg, saveMjpegFormConfig]);

  const handleForgetMjpegSettings = useCallback(async () => {
    setActionError("");
    const saved = await mjpeg.forgetConfig();
    if (saved && mountedRef.current) {
      syncedMjpegRevRef.current = saved.revision;
      setMjpegUrlInput("");
      setMjpegCredMode("clear");
      setMjpegUsername("");
      setMjpegPassword("");
      mjpegCredUrlRef.current = "";
      setMjpegAuthOpen(false);
    }
  }, [mjpeg]);

  const usbStatusPill = !usb.support.supported
    ? { label: "不支持", tone: TONE_CLASS.off }
    : usb.isLive
      ? { label: "实时预览中", tone: TONE_CLASS.ok }
      : usb.isStarting
        ? { label: "正在打开…", tone: TONE_CLASS.info }
        : usb.status === "error"
          ? { label: "连接异常", tone: TONE_CLASS.bad }
          : { label: "未启动", tone: TONE_CLASS.off };

  const mjpegStatusPill = mjpeg.isStreaming
    ? { label: mjpegCaps.canWatchShare ? "观看分享中" : "实时流中", tone: TONE_CLASS.ok }
    : mjpeg.isConnecting
      ? { label: "正在连接…", tone: TONE_CLASS.info }
      : mjpeg.isReconnecting
        ? { label: `等待重连 (${mjpeg.reconnectAttempt}/${mjpeg.maxReconnectAttempts})`, tone: TONE_CLASS.warn }
        : mjpeg.isInterrupted
          ? { label: "连接已中断", tone: TONE_CLASS.warn }
          : mjpeg.status === "error"
            ? { label: "连接异常", tone: TONE_CLASS.bad }
            : { label: "未连接", tone: TONE_CLASS.off };

  return (
    <div className="ob-page camera-page" id="camera-page">
      {isXiaozhiSource && isOfficialMode && (
        <section className="camera-banner ob-card" role="status" id="camera-official-banner">
          <div className="camera-banner-text">
            <AlertTriangle size={16} aria-hidden="true" />
            <span>当前处于「官方小智」链路，无法查看小智抓拍画面；切到「内置语音」后可用，本机 USB 摄像头不受影响。</span>
          </div>
          {onNavigate && (
            <button
              type="button"
              className="btn btn-hud-primary"
              id="camera-switch-builtin-btn"
              onClick={() => {
                requestVoiceGoto({ tab: "service" });
                onNavigate("/voice");
              }}
            >
              前往语音中心切换
            </button>
          )}
        </section>
      )}

      {isXiaozhiSource && !isOfficialMode && !view.running && builtinStatus && (
        <section className="camera-banner ob-card" role="status" id="camera-stopped-banner">
          <div className="camera-banner-text">
            <AlertTriangle size={16} aria-hidden="true" />
            <span>内置语音服务没有运行，小智设备连不上本机，所以看不到画面。</span>
          </div>
          <button
            type="button"
            className="btn btn-hud-primary"
            id="camera-start-builtin-btn"
            disabled={startingServer}
            onClick={handleStartBuiltin}
          >
            {startingServer ? "正在启动…" : "启动内置语音服务"}
          </button>
        </section>
      )}

      {isXiaozhiSource && !isOfficialMode && view.pendingCount > 0 && (
        <section className="camera-banner camera-banner--info ob-card" role="status">
          <div className="camera-banner-text">
            <Sparkles size={16} aria-hidden="true" />
            <span>有 {view.pendingCount} 台新的小智设备在等你允许，允许后才能看它的摄像头。</span>
          </div>
          {onNavigate && (
            <button
              type="button"
              className="btn btn-ghost"
              onClick={() => {
                requestVoiceGoto({ tab: "devices", group: "builtin-devices" });
                onNavigate("/voice");
              }}
            >
              去允许设备
            </button>
          )}
        </section>
      )}

      <div className="camera-grid">
        <aside className="camera-sidebar hud-card ob-card" aria-label="摄像头来源与设备">
          {showSourceTabs && (
            <div
              className="camera-source-tabs"
              id="camera-source-tabs"
              data-count={availableSources.length}
              role="tablist"
              aria-label="视频源"
            >
              {availableSources.map((srcKey) => {
                const meta = SOURCE_TAB_META[srcKey];
                const Icon = meta.Icon;
                const activeTab = effectiveSource === srcKey;
                return (
                  <button
                    key={srcKey}
                    type="button"
                    role="tab"
                    id={meta.id}
                    aria-selected={activeTab}
                    aria-controls={meta.panelId}
                    tabIndex={activeTab ? 0 : -1}
                    className={`camera-source-tab${activeTab ? " is-active" : ""}`}
                    onClick={() => handleSelectSource(srcKey)}
                    onKeyDown={(e) => handleSourceTabKeyDown(e, srcKey)}
                  >
                    <Icon size={13} aria-hidden="true" />
                    <span>{meta.label}</span>
                  </button>
                );
              })}
            </div>
          )}

          {isUsbSource ? (
            <div
              className="camera-usb-panel"
              id={showSourceTabs ? "camera-source-panel-usb" : "camera-usb-panel"}
              role={showSourceTabs ? "tabpanel" : undefined}
              aria-labelledby={showSourceTabs ? "camera-source-usb" : undefined}
            >
              <div id={showSourceTabs ? "camera-usb-panel" : undefined}>
                <div className="camera-section-head">
                  <h2>本机摄像头</h2>
                  <span className={`ob-pill ${usbStatusPill.tone}`} id="camera-usb-status-pill">
                    {usbStatusPill.label}
                  </span>
                </div>
                <label className="camera-usb-field">
                  <span>摄像头设备</span>
                  <select
                    id="camera-usb-device-select"
                    className="text-input camera-usb-select"
                    value={usb.selectedDeviceId}
                    disabled={!usb.support.supported || usb.isStarting}
                    onChange={(e) => usb.selectDevice(e.target.value)}
                  >
                    {selectedUsbDeviceMissing && (
                      <option value={usb.selectedDeviceId} disabled>
                        已断开的摄像头（请另选）
                      </option>
                    )}
                    {selectedUsbDevicePending && (
                      <option value={usb.selectedDeviceId}>
                        上次使用的摄像头
                      </option>
                    )}
                    {usb.devices.length === 0 ? (
                      <option value="">{selectedUsbDeviceMissing ? "重新选择默认摄像头" : "默认摄像头"}</option>
                    ) : (
                      usb.devices.map((dev) => (
                        <option key={dev.deviceId} value={dev.deviceId}>
                          {dev.label}
                        </option>
                      ))
                    )}
                  </select>
                </label>
                <div className="camera-usb-preset-row">
                  <label className="camera-usb-field">
                    <span>分辨率</span>
                    <select
                      id="camera-usb-resolution-select"
                      className="text-input camera-usb-select"
                      value={usb.resolutionPreset}
                      disabled={!usb.support.supported || usb.isStarting}
                      onChange={(e) => usb.selectResolutionPreset(e.target.value)}
                    >
                      {USB_RESOLUTION_PRESETS.map((preset) => (
                        <option key={preset.id} value={preset.id}>
                          {preset.label}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="camera-usb-field">
                    <span>帧率上限</span>
                    <select
                      id="camera-usb-fps-select"
                      className="text-input camera-usb-select"
                      value={String(usb.fpsPreset)}
                      disabled={!usb.support.supported || usb.isStarting}
                      onChange={(e) => usb.selectFpsPreset(Number(e.target.value))}
                    >
                      {USB_FPS_PRESETS.map((fpsVal) => (
                        <option key={fpsVal} value={String(fpsVal)}>
                          {fpsVal} FPS
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
                {usb.isLive && (usb.hardwareControls.canLockFocus || usb.hardwareControls.canLockExposure) && (
                  <div className="camera-usb-hw-row" id="camera-usb-hw-controls">
                    {usb.hardwareControls.canLockFocus && (
                      <button
                        type="button"
                        id="camera-usb-focus-lock"
                        className={`camera-icon-btn camera-tool-chip${usb.hardwareControls.focusLocked ? " is-on" : ""}`}
                        aria-pressed={usb.hardwareControls.focusLocked}
                        onClick={() => void usb.toggleFocusLock()}
                      >
                        <Lock size={13} aria-hidden="true" />
                        <span>{usb.hardwareControls.focusLocked ? "已锁对焦" : "锁定对焦"}</span>
                      </button>
                    )}
                    {usb.hardwareControls.canLockExposure && (
                      <button
                        type="button"
                        id="camera-usb-exposure-lock"
                        className={`camera-icon-btn camera-tool-chip${usb.hardwareControls.exposureLocked ? " is-on" : ""}`}
                        aria-pressed={usb.hardwareControls.exposureLocked}
                        onClick={() => void usb.toggleExposureLock()}
                      >
                        <Lock size={13} aria-hidden="true" />
                        <span>{usb.hardwareControls.exposureLocked ? "已锁曝光" : "锁定曝光"}</span>
                      </button>
                    )}
                  </div>
                )}
                <p className="camera-usb-note">
                  {usb.support.supported
                    ? "自动记住上次镜头、清晰度与翻转方向；不支持所选档位时自动退回相近规格，切页或收进托盘后自动停止释放。"
                    : usb.support.reason}
                </p>
              </div>
            </div>
          ) : isMjpegSource ? (
            <div
              className="camera-mjpeg-panel"
              id={showSourceTabs ? "camera-source-panel-mjpeg" : "camera-mjpeg-panel"}
              role={showSourceTabs ? "tabpanel" : undefined}
              aria-labelledby={showSourceTabs ? "camera-source-mjpeg" : undefined}
            >
              <div id={showSourceTabs ? "camera-mjpeg-panel" : undefined} className="camera-mjpeg-inner">
                <div className="camera-section-head">
                  <h2>{mjpegCaps.canWatchShare ? "电脑分享画面" : "局域网视频"}</h2>
                  <span className={`ob-pill ${mjpegStatusPill.tone}`} id="camera-mjpeg-status-pill">
                    {mjpegStatusPill.label}
                  </span>
                </div>

                {mjpegCaps.canWatchShare ? (
                  <div className="camera-empty-devices" id="camera-mjpeg-remote-card">
                    <p>观看电脑端分享的局域网视频</p>
                    <small>
                      请在电脑桌面端「摄像头 → 局域网视频」勾选「本次允许已配对手机观看」并点击连接后，再点右侧「观看分享」。同时仅允许 1 台已配对手机观看，手机端不显示摄像头地址与账号密码。
                    </small>
                  </div>
                ) : (
                  <form className="camera-mjpeg-form" onSubmit={handleSaveMjpegSettings} noValidate>
                    <label className="camera-usb-field">
                      <span>MJPEG 视频流地址</span>
                      <input
                        ref={mjpegUrlInputRef}
                        id="camera-mjpeg-url"
                        type="url"
                        className="text-input camera-mjpeg-input"
                        placeholder="http://<device-ip>:81/stream"
                        value={mjpegUrlInput}
                        disabled={mjpeg.savingSettings}
                        autoComplete="off"
                        spellCheck={false}
                        onChange={(e) => handleMjpegUrlChange(e.target.value)}
                      />
                    </label>
                    <div className="camera-mjpeg-presets" id="camera-mjpeg-presets" aria-label="常见设备地址模板">
                      {MJPEG_QUICK_PRESETS.map((preset) => (
                        <button
                          key={preset.id}
                          type="button"
                          id={`camera-mjpeg-preset-${preset.id}`}
                          className="camera-preset-chip"
                          disabled={mjpeg.savingSettings}
                          onClick={() => handleApplyMjpegPreset(preset)}
                        >
                          {preset.label}
                        </button>
                      ))}
                    </div>
                    <p className="camera-usb-note">
                      仅限同局域网 IPv4，支持端口 80/81/8080/8081/443/8443 与路径 /video、/videofeed、/stream、/live、/mjpeg、/mjpeg/1、/cam.mjpeg（如闲置手机 IP Webcam、ESP32-CAM）。
                    </p>

                    <div className="camera-mjpeg-auth-box">
                      <button
                        type="button"
                        id="camera-mjpeg-auth-toggle"
                        className="camera-mjpeg-auth-toggle"
                        aria-expanded={mjpegAuthOpen}
                        onClick={() => setMjpegAuthOpen((prev) => !prev)}
                      >
                        <span className="camera-mjpeg-auth-title">
                          <Lock size={13} aria-hidden="true" />
                          <span>需要登录（仅 HTTPS）</span>
                          {mjpegHasSavedCreds && mjpegCredMode === "keep" && !mjpegUrlChanged && (
                            <span className="ob-pill ob-pill--ok" id="camera-mjpeg-cred-badge">已保存</span>
                          )}
                        </span>
                        {mjpegAuthOpen ? <ChevronUp size={14} aria-hidden="true" /> : <ChevronDown size={14} aria-hidden="true" />}
                      </button>

                      {mjpegAuthOpen && (
                        <div className="camera-mjpeg-auth-fields" id="camera-mjpeg-auth-fields">
                          {!mjpegIsHttpsUrl ? (
                            <p className="camera-usb-note">
                              明文 HTTP 视频流仅支持匿名访问；如需账号密码请把地址改为 https:// 开头。
                            </p>
                          ) : mjpegHasSavedCreds && mjpegCredMode === "keep" && !mjpegUrlChanged ? (
                            <div className="camera-mjpeg-cred-actions">
                              <span className="camera-usb-note">当前地址已安全保存登录凭据（不回显密码）。</span>
                              <div className="camera-mjpeg-btn-row">
                                <button
                                  type="button"
                                  className="btn btn-ghost"
                                  id="camera-mjpeg-cred-replace"
                                  onClick={() => {
                                    mjpegCredUrlRef.current = trimmedMjpegUrl;
                                    setMjpegCredMode("set");
                                  }}
                                >
                                  更换凭据
                                </button>
                                <button
                                  type="button"
                                  className="btn btn-ghost"
                                  id="camera-mjpeg-cred-clear"
                                  onClick={() => setMjpegCredMode("clear")}
                                >
                                  删除凭据
                                </button>
                              </div>
                            </div>
                          ) : (
                            <>
                              {mjpegHasSavedCreds && mjpegUrlChanged && (
                                <p className="camera-usb-note">
                                  更换视频地址后不会沿用旧凭据；留空保存将按匿名访问，如需登录请填写新账号密码。
                                </p>
                              )}
                              <label className="camera-usb-field">
                                <span>用户名</span>
                                <input
                                  id="camera-mjpeg-username"
                                  type="text"
                                  className="text-input camera-mjpeg-input"
                                  value={mjpegUsername}
                                  autoComplete="off"
                                  onChange={(e) => {
                                    setMjpegUsername(e.target.value);
                                    mjpegCredUrlRef.current = trimmedMjpegUrl;
                                    setMjpegCredMode("set");
                                  }}
                                />
                              </label>
                              <label className="camera-usb-field">
                                <span>密码</span>
                                <input
                                  id="camera-mjpeg-password"
                                  type="password"
                                  className="text-input camera-mjpeg-input"
                                  value={mjpegPassword}
                                  autoComplete="new-password"
                                  onChange={(e) => {
                                    setMjpegPassword(e.target.value);
                                    mjpegCredUrlRef.current = trimmedMjpegUrl;
                                    setMjpegCredMode("set");
                                  }}
                                />
                              </label>
                              {mjpegCredMode === "set" && (
                                <button
                                  type="button"
                                  className="btn btn-ghost"
                                  onClick={() => {
                                    setMjpegUsername("");
                                    setMjpegPassword("");
                                    mjpegCredUrlRef.current = "";
                                    setMjpegCredMode(
                                      mjpegCorrupted && !mjpegUrlChanged
                                        ? "corrupt"
                                        : mjpegHasSavedCreds && !mjpegUrlChanged
                                          ? "keep"
                                          : "clear",
                                    );
                                  }}
                                >
                                  取消填写（匿名/保留原设置）
                                </button>
                              )}
                            </>
                          )}
                        </div>
                      )}
                    </div>

                    {mjpegCorruptUnresolved && (
                      <div className="camera-mjpeg-corrupt-actions" id="camera-mjpeg-corrupt-actions">
                        <p className="camera-usb-note">
                          已保存的凭据缺失或损坏，请显式选择修复方式（不会在保存时静默改为匿名）：
                        </p>
                        <div className="camera-mjpeg-btn-row">
                          {mjpegIsHttpsUrl && (
                            <button
                              type="button"
                              className="btn btn-ghost"
                              id="camera-mjpeg-corrupt-reenter"
                              onClick={() => {
                                setMjpegAuthOpen(true);
                                mjpegCredUrlRef.current = trimmedMjpegUrl;
                                setMjpegCredMode("set");
                              }}
                            >
                              重新填写凭据
                            </button>
                          )}
                          <button
                            type="button"
                            className="btn btn-ghost"
                            id="camera-mjpeg-corrupt-clear"
                            onClick={() => setMjpegCredMode("clear")}
                          >
                            改用匿名保存
                          </button>
                        </div>
                      </div>
                    )}

                    <div className="camera-mjpeg-btn-row">
                      <button
                        type="submit"
                        className="btn btn-hud-primary"
                        id="camera-mjpeg-save-btn"
                        disabled={mjpeg.savingSettings || !trimmedMjpegUrl || mjpegCorruptUnresolved}
                      >
                        {mjpeg.savingSettings ? "保存中…" : "保存设置"}
                      </button>
                      {mjpegDirty && !mjpegCorruptUnresolved && (
                        <button
                          type="button"
                          className="btn btn-ghost"
                          id="camera-mjpeg-save-connect-btn"
                          disabled={mjpeg.savingSettings || !trimmedMjpegUrl || mjpegBusy}
                          onClick={() => void handleSaveAndConnectMjpeg()}
                        >
                          保存并连接
                        </button>
                      )}
                      {(mjpeg.settings?.configured || mjpegCorrupted) && (
                        <button
                          type="button"
                          className="btn btn-ghost"
                          id="camera-mjpeg-forget-btn"
                          disabled={mjpeg.savingSettings}
                          onClick={() => void handleForgetMjpegSettings()}
                        >
                          清除配置
                        </button>
                      )}
                    </div>

                    <label
                      className="camera-mjpeg-share-row"
                      title={mjpegBusy ? "请先断开当前视频后再更改手机分享开关" : "勾选后仅本次连接允许 1 台已配对手机观看，断开或重连后自动重置"}
                    >
                      <input
                        id="camera-mjpeg-share-lan"
                        type="checkbox"
                        checked={mjpeg.shareLan}
                        disabled={mjpegBusy}
                        onChange={(e) => mjpeg.setShareLan(e.target.checked)}
                      />
                      <span>本次允许已配对手机观看</span>
                    </label>
                    {(mjpeg.shareLan || mjpeg.activeShareLan) && (
                      <p className="camera-usb-note" id="camera-mjpeg-share-note">
                        仅本次连接生效，最多 1 台已配对手机可看（局域网明文 HTTP 传输）；电脑断开、重连、切页或收进托盘后自动停止分享。
                      </p>
                    )}
                    <label
                      className="camera-mjpeg-share-row"
                      title="仅在已正常出图后意外断流时退避重连最多 3 次（2s / 4s / 8s），自动重连绝不续开手机分享"
                    >
                      <input
                        id="camera-mjpeg-auto-reconnect"
                        type="checkbox"
                        checked={mjpeg.autoReconnect}
                        onChange={(e) => mjpeg.setAutoReconnect(e.target.checked)}
                      />
                      <span>断流自动重连（最多 3 次）</span>
                    </label>
                  </form>
                )}
              </div>
            </div>
          ) : (
            <div
              id="camera-source-panel-xiaozhi"
              role={showSourceTabs ? "tabpanel" : undefined}
              aria-labelledby={showSourceTabs ? "camera-source-xiaozhi" : undefined}
            >
              <div className="camera-section-head">
                <h2>小智设备</h2>
                <span className="ob-pill ob-pill--off">{view.devices.length} 台已允许</span>
              </div>
              {view.devices.length === 0 ? (
                <div className="camera-empty-devices" id="camera-no-devices">
                  <p>还没有已允许的小智设备。</p>
                  <small>插上 USB 线在「语音中心 → 设备」一键配网并指向本机，开机后点一次允许即可。</small>
                  {onNavigate && (
                    <button
                      type="button"
                      className="btn btn-ghost camera-empty-action"
                      onClick={() => {
                        requestVoiceGoto({ tab: "devices", group: "device-usb-provision" });
                        onNavigate("/voice");
                      }}
                    >
                      <span>去 USB 一键配网</span>
                      <ArrowUpRight size={13} aria-hidden="true" />
                    </button>
                  )}
                </div>
              ) : (
                <div className="camera-device-list" role="listbox" aria-label="已允许的小智设备">
                  {view.devices.map((dev) => {
                    const selected = dev.deviceId === selectedDeviceId;
                    const liveOnline = selected ? captureState.online : dev.online;
                    const liveCanCapture = selected ? captureState.canCapture : dev.canCapture;
                    const liveStateLabel = selected ? captureState.sessionStateLabel : (dev.online ? dev.sessionStateLabel : "离线");
                    const liveHasCamera = selected ? captureState.hasCameraTool : dev.hasCameraTool;
                    return (
                      <button
                        key={dev.deviceId}
                        type="button"
                        role="option"
                        aria-selected={selected}
                        className={`camera-device-item${selected ? " is-selected" : ""}`}
                        onClick={() => setSelectedDeviceId(dev.deviceId)}
                      >
                        <div className="camera-device-row">
                          <strong>{dev.title}</strong>
                          <span
                            className={`ob-pill ${
                              liveCanCapture ? TONE_CLASS.ok : liveOnline ? TONE_CLASS.warn : TONE_CLASS.off
                            }`}
                          >
                            {liveOnline ? liveStateLabel : "离线"}
                          </span>
                        </div>
                        <div className="camera-device-meta">
                          {dev.ip && <span>{dev.ip}</span>}
                          {dev.model && <span>{dev.model}</span>}
                          {liveHasCamera === true && <span>支持拍照</span>}
                          {liveHasCamera === false && <span>不支持拍照</span>}
                          {liveOnline && liveHasCamera === null && <span>正在读取能力…</span>}
                        </div>
                      </button>
                    );
                  })}
                </div>
              )}

              <div className="camera-service-row">
                <span
                  className={`ob-pill ${!isOfficialMode && view.running ? TONE_CLASS.ok : TONE_CLASS.off}`}
                  id="camera-service-pill"
                  title={!isOfficialMode && view.running ? `内置语音端口 ${view.httpPort}` : undefined}
                >
                  <Radio size={12} aria-hidden="true" />
                  <span>
                    {isOfficialMode
                      ? "当前为官方链路"
                      : view.running
                        ? "内置语音运行中"
                        : "内置语音未启动"}
                  </span>
                </span>
                {onNavigate && (
                  <button
                    type="button"
                    className="btn btn-ghost camera-jump-voice"
                    id="camera-open-voice-center"
                    onClick={() => onNavigate("/voice")}
                  >
                    <span>语音中心</span>
                    <ArrowUpRight size={13} aria-hidden="true" />
                  </button>
                )}
              </div>
            </div>
          )}
        </aside>

        <section className="camera-stage hud-card ob-card" aria-label="摄像头画面">
          <div className="camera-toolbar" role="toolbar" aria-label="画面控制">
            <div className="camera-toolbar-main">
              {isUsbSource ? (
                <button
                  type="button"
                  className={`btn ${usb.isLive || usb.isStarting ? "btn-ghost" : "btn-hud-primary"} camera-capture-btn`}
                  id="camera-usb-toggle-btn"
                  aria-pressed={usb.isLive || usb.isStarting}
                  disabled={!usb.support.supported}
                  onClick={() => {
                    if (usb.isLive || usb.isStarting) usb.stop();
                    else void usb.start();
                  }}
                  title={
                    !usb.support.supported
                      ? usb.support.reason
                      : usb.isStarting
                        ? "取消正在打开的摄像头预览"
                        : usb.isLive
                          ? "停止本机摄像头预览并释放设备"
                          : "打开本机 USB 摄像头实时预览"
                  }
                >
                  {usb.isStarting ? (
                    <>
                      <RefreshCw size={15} className="spin" aria-hidden="true" />
                      <span>取消打开</span>
                    </>
                  ) : usb.isLive ? (
                    <>
                      <Square size={14} aria-hidden="true" />
                      <span>停止预览</span>
                    </>
                  ) : (
                    <>
                      <Play size={15} aria-hidden="true" />
                      <span>开始预览</span>
                    </>
                  )}
                </button>
              ) : isMjpegSource ? (
                <button
                  type="button"
                  className={`btn ${mjpegBusy ? "btn-ghost" : "btn-hud-primary"} camera-capture-btn`}
                  id="camera-mjpeg-toggle-btn"
                  aria-pressed={mjpegBusy}
                  disabled={!mjpegBusy && !mjpegCanConnect}
                  onClick={() => {
                    if (mjpegBusy) mjpeg.stop();
                    else void mjpeg.connect();
                  }}
                  title={
                    mjpeg.isConnecting
                      ? "取消正在建立的局域网视频连接"
                      : mjpeg.isStreaming
                        ? (mjpegCaps.canWatchShare ? "断开观看电脑分享画面" : "断开局域网视频并释放摄像头连接")
                        : !mjpegCanConnect
                          ? (mjpegDirty ? "地址或凭据有未保存改动，请先点击左侧「保存设置」" : "请先在左侧填写并保存局域网视频地址")
                          : mjpegCaps.canWatchShare
                            ? "观看电脑端当前分享的局域网视频流"
                            : "连接已保存的局域网 MJPEG 视频流"
                  }
                >
                  {mjpeg.isConnecting ? (
                    <>
                      <RefreshCw size={15} className="spin" aria-hidden="true" />
                      <span>取消连接</span>
                    </>
                  ) : mjpeg.isReconnecting ? (
                    <>
                      <Square size={14} aria-hidden="true" />
                      <span>取消重连</span>
                    </>
                  ) : mjpeg.isStreaming ? (
                    <>
                      <Square size={14} aria-hidden="true" />
                      <span>{mjpegCaps.canWatchShare ? "断开观看" : "断开"}</span>
                    </>
                  ) : (
                    <>
                      <Play size={15} aria-hidden="true" />
                      <span>
                        {mjpegCaps.canWatchShare
                          ? (mjpeg.isInterrupted ? "重新观看" : "观看分享")
                          : (mjpeg.isInterrupted ? "重新连接" : "连接")}
                      </span>
                    </>
                  )}
                </button>
              ) : (
                <>
                  <button
                    type="button"
                    className={`btn ${isWaitingFrame ? "btn-ghost" : "btn-hud-primary"} camera-capture-btn`}
                    id="camera-capture-btn"
                    disabled={!isWaitingFrame && !effectiveCanCapture}
                    onClick={() => {
                      if (isWaitingFrame) void handleClearFrame();
                      else void triggerCapture({ silent: false });
                    }}
                    title={
                      isWaitingFrame
                        ? "取消当前等待中的抓拍请求并清除未完成票据"
                        : !effectiveCanCapture
                          ? disabledHint || "请先选择在线且支持拍照的小智设备"
                          : captureState.hasCameraTool === null
                            ? "正在同步设备能力清单；点击抓拍会自动触发同步并拍照"
                            : "让小智拍一张当前画面"
                    }
                  >
                    {isWaitingFrame ? (
                      <>
                        <X size={15} aria-hidden="true" />
                        <span>取消等待</span>
                      </>
                    ) : (
                      <>
                        <Camera size={15} aria-hidden="true" />
                        <span>抓拍</span>
                      </>
                    )}
                  </button>
                  <button
                    type="button"
                    className={`btn ${autoRefresh ? "btn-hud-primary" : "btn-ghost"} camera-auto-btn`}
                    id="camera-auto-toggle"
                    aria-pressed={autoRefresh}
                    disabled={!effectiveCanCapture && !autoRefresh}
                    onClick={handleToggleAuto}
                    title={
                      !effectiveCanCapture && !autoRefresh
                        ? disabledHint || "请先选择在线且支持拍照的小智设备"
                        : "上一张传回后自动续拍；你和小智说话时会自动暂停"
                    }
                  >
                    {autoRefresh ? <Pause size={14} aria-hidden="true" /> : <Play size={14} aria-hidden="true" />}
                    <span>{autoRefresh ? "停止连续刷新" : "连续刷新"}</span>
                  </button>
                </>
              )}
            </div>
            <div className="camera-toolbar-tools">
              <button
                type="button"
                className={`camera-icon-btn camera-tool-chip${overlayMode !== "off" ? " is-on" : ""}`}
                id="camera-overlay-btn"
                aria-pressed={overlayMode !== "off"}
                aria-label="切换辅助线"
                title="切换预览框辅助线（关 / 十字线 / 九宫格；基于预览框叠加，不影响保存与垫图）"
                onClick={cycleOverlayMode}
              >
                <Crosshair size={14} aria-hidden="true" />
                <span>{OVERLAY_LABELS[overlayMode]}</span>
              </button>
              <button
                type="button"
                className="camera-icon-btn"
                id="camera-zoom-out"
                aria-label="缩小预览"
                title="缩小预览（滚轮也可缩放）"
                disabled={!hasExportableFrame || zoomState.scale <= ZOOM_MIN}
                onClick={() => adjustZoom(-ZOOM_STEP)}
              >
                <ZoomOut size={14} aria-hidden="true" />
              </button>
              <button
                type="button"
                className="camera-icon-btn camera-tool-chip camera-zoom-chip"
                id="camera-zoom-reset"
                aria-label="重置预览缩放"
                title="双击画面或点击此处重置为 100%"
                disabled={!hasExportableFrame || zoomState.scale === ZOOM_MIN}
                onClick={resetZoom}
              >
                <span>{Math.round(zoomState.scale * 100)}%</span>
              </button>
              <button
                type="button"
                className="camera-icon-btn"
                id="camera-zoom-in"
                aria-label="放大预览"
                title="放大预览（最高 400%，放大后可拖动画面；不影响保存与垫图）"
                disabled={!hasExportableFrame || zoomState.scale >= ZOOM_MAX}
                onClick={() => adjustZoom(ZOOM_STEP)}
              >
                <ZoomIn size={14} aria-hidden="true" />
              </button>
              <button
                type="button"
                className={`camera-icon-btn camera-tool-chip${viewPrefs.mirror ? " is-on" : ""}`}
                id="camera-mirror-btn"
                aria-pressed={viewPrefs.mirror}
                aria-label="水平镜像"
                title="水平镜像"
                onClick={() => updateViewPref("mirror")}
              >
                <FlipHorizontal2 size={14} aria-hidden="true" />
                <span>镜像</span>
              </button>
              <button
                type="button"
                className={`camera-icon-btn camera-tool-chip${viewPrefs.flip180 ? " is-on" : ""}`}
                id="camera-flip-btn"
                aria-pressed={viewPrefs.flip180}
                aria-label="旋转 180°"
                title="旋转 180°（摄像头倒装时用）"
                onClick={() => updateViewPref("flip180")}
              >
                <RotateCw size={14} aria-hidden="true" />
                <span>旋转</span>
              </button>
              <button
                type="button"
                className="camera-icon-btn camera-tool-chip"
                id="camera-download-btn"
                aria-label="保存当前照片"
                title={
                  !hasExportableFrame
                    ? (isUsbSource ? "请先开始预览" : isMjpegSource ? "请先连接视频流" : "请先抓拍一张画面")
                    : "保存当前画面为 PNG（含当前镜像与旋转方向）"
                }
                disabled={!hasExportableFrame || savingFrame}
                onClick={() => void handleDownloadFrame()}
              >
                <Download size={14} aria-hidden="true" />
                <span>保存</span>
              </button>
              {onNavigate && (
                <button
                  type="button"
                  className="camera-icon-btn camera-tool-chip"
                  id="camera-to-draw-btn"
                  aria-label="设为画板参考底图"
                  title={
                    !hasExportableFrame
                      ? (isUsbSource ? "请先开始预览，再垫入创作画板作摆位参考" : isMjpegSource ? "请先连接视频流，再垫入创作画板作摆位参考" : "请先抓拍一张画面，再垫入创作画板作摆位参考")
                      : (isUsbSource || isMjpegSource)
                        ? "设为创作画板的临时参考底图（不参与雕刻、不自动存盘；开刻前用“走边框”核对）"
                        : "设为创作画板的参考底图（只作摆位参考、不参与雕刻；照片未与激光平台标定，开刻前用“走边框”核对）"
                  }
                  disabled={!hasExportableFrame || savingFrame}
                  onClick={() => void handleOfferDrawReference()}
                >
                  <ImagePlus size={14} aria-hidden="true" />
                  <span>垫入画板</span>
                </button>
              )}
              {isXiaozhiSource && (
                <button
                  type="button"
                  className="camera-icon-btn"
                  id="camera-clear-btn"
                  aria-label="清空画面"
                  title={!frame ? "当前没有画面需要清空" : "清空画面"}
                  disabled={!frame}
                  onClick={handleClearFrame}
                >
                  <Trash2 size={14} aria-hidden="true" />
                </button>
              )}
            </div>
          </div>

          {isUsbSource && usb.notice && !displayError && (
            <p className="camera-hint camera-hint--info" id="camera-usb-notice">
              {usb.notice}
            </p>
          )}
          {isMjpegSource && mjpeg.notice && !displayError && (
            <p className="camera-hint camera-hint--info" id="camera-mjpeg-notice">
              {mjpeg.notice}
            </p>
          )}
          {isMjpegSource && mjpegCaps.canConfigure && mjpegCorrupted && !displayError && (
            <p className="camera-hint camera-hint--warn" id="camera-mjpeg-corrupt-hint">
              {mjpeg.settings?.warning || "已保存的局域网摄像头配置或凭据已损坏，请重新保存或点击「清除配置」。"}
            </p>
          )}
          {isMjpegSource && mjpegCaps.canConfigure && mjpegDirty && !displayError && (
            <p className="camera-hint camera-hint--warn" id="camera-mjpeg-dirty-hint">
              局域网视频设置已修改，请先点击左侧「保存设置」后再连接。
            </p>
          )}
          {isXiaozhiSource && disabledHint && Boolean(frame?.data_url) && !isOfficialMode && view.running && (
            <p className="camera-hint camera-hint--warn" id="camera-disabled-reason">
              {disabledHint}
            </p>
          )}
          {isXiaozhiSource && autoRefresh && autoGate.pausedReason && (
            <p className="camera-hint camera-hint--info" id="camera-auto-paused-reason">
              {autoGate.pausedReason}
            </p>
          )}
          {displayError && (
            <div className="camera-error" role="alert" id="camera-error-box">
              <div className="camera-error-body">
                <AlertTriangle size={15} aria-hidden="true" />
                <span>{displayError}</span>
              </div>
              <button
                type="button"
                className="camera-error-dismiss"
                id="camera-error-dismiss"
                aria-label="关闭错误提示"
                title="关闭错误提示"
                onClick={handleDismissError}
              >
                <X size={14} aria-hidden="true" />
              </button>
            </div>
          )}

          <div
            ref={viewportRef}
            className={`camera-viewport${zoomState.scale > ZOOM_MIN && hasExportableFrame ? " is-zoomed" : ""}${isPanning ? " is-panning" : ""}`}
            id="camera-viewport"
            onPointerDown={handleViewportPointerDown}
            onPointerMove={handleViewportPointerMove}
            onPointerUp={handleViewportPointerEnd}
            onPointerCancel={handleViewportPointerEnd}
            onLostPointerCapture={handleViewportPointerEnd}
            onDoubleClick={resetZoom}
          >
            {isUsbSource ? (
              <>
                <div
                  className="camera-stage-pan"
                  style={
                    zoomState.scale > ZOOM_MIN
                      ? { transform: `translate(${zoomState.x}px, ${zoomState.y}px) scale(${zoomState.scale})` }
                      : undefined
                  }
                >
                  <video
                    ref={usb.videoRef}
                    id="camera-usb-video"
                    className="camera-frame-img camera-usb-video"
                    autoPlay
                    muted
                    playsInline
                    hidden={!usb.isLive}
                    style={imgTransform ? { transform: imgTransform } : undefined}
                    onLoadedMetadata={usb.syncVideoMetadata}
                    onResize={usb.syncVideoMetadata}
                  />
                </div>
                {!usb.isLive && (
                  <div className="camera-placeholder" id="camera-placeholder">
                    <Video size={36} aria-hidden="true" />
                    <strong>
                      {usb.isStarting
                        ? "正在打开本机摄像头…"
                        : usb.support.supported
                          ? "点上方「开始预览」查看本机摄像头"
                          : "当前环境不支持本机摄像头"}
                    </strong>
                    <span>
                      {usb.support.supported
                        ? "支持 720p 流畅预览，无需启动内置语音服务；画面只在当前窗口显示，不会自动上传或留盘。"
                        : usb.support.reason}
                    </span>
                  </div>
                )}
                {usb.isLive && (
                  <div className="camera-overlay camera-overlay--top">
                    <span className="ob-pill ob-pill--ok" id="camera-source-pill">
                      本机摄像头
                    </span>
                    <span className="ob-pill ob-pill--ok" id="camera-live-pill">
                      实时预览中{usb.fps ? ` · ${usb.fps} 帧/秒` : ""}
                    </span>
                  </div>
                )}
                {usb.isLive && (usb.resolution || usb.activeDeviceLabel) && (
                  <div className="camera-overlay camera-overlay--bottom">
                    {usb.resolution && (
                      <span className="camera-meta-chip" id="camera-resolution">
                        {usb.resolution.width} × {usb.resolution.height}
                      </span>
                    )}
                    {usb.activeDeviceLabel && (
                      <span className="camera-meta-chip" id="camera-usb-device-chip">
                        {usb.activeDeviceLabel}
                      </span>
                    )}
                  </div>
                )}
              </>
            ) : isMjpegSource ? (
              <>
                <div
                  className="camera-stage-pan"
                  style={
                    zoomState.scale > ZOOM_MIN
                      ? { transform: `translate(${zoomState.x}px, ${zoomState.y}px) scale(${zoomState.scale})` }
                      : undefined
                  }
                >
                  <canvas
                    ref={mjpeg.canvasRef}
                    id="camera-mjpeg-canvas"
                    className="camera-frame-img camera-usb-video"
                    hidden={!(mjpeg.isStreaming && mjpeg.hasFrame)}
                    style={imgTransform ? { transform: imgTransform } : undefined}
                  />
                </div>
                {!(mjpeg.isStreaming && mjpeg.hasFrame) && (
                  <div className="camera-placeholder" id="camera-placeholder">
                    <Wifi size={36} aria-hidden="true" />
                    <strong>
                      {mjpeg.isConnecting
                        ? "正在连接局域网视频并等待首帧…"
                        : mjpegCaps.canWatchShare
                          ? "点上方「观看分享」查看电脑分享画面"
                          : mjpeg.settings?.configured
                            ? "点上方「连接」查看局域网视频"
                            : "请先在左侧保存局域网视频地址"}
                    </strong>
                    <span>
                      {mjpegCaps.canWatchShare
                        ? "需电脑桌面端主动开启分享且正在播放；打开本页不会自动拉流，离开页面立即断开。"
                        : "全部流量由 MOSS 本机代理并校验帧格式，不放宽浏览器外链权限；切页或收进托盘后自动断流释放摄像头。"}
                    </span>
                  </div>
                )}
                {mjpeg.isStreaming && mjpeg.hasFrame && (
                  <div className="camera-overlay camera-overlay--top">
                    <span className="ob-pill ob-pill--ok" id="camera-source-pill">
                      {mjpegCaps.canWatchShare ? "电脑分享画面" : "局域网视频"}
                    </span>
                    <span className="ob-pill ob-pill--ok" id="camera-live-pill">
                      {mjpegCaps.canWatchShare ? "旁观中" : mjpeg.activeShareLan ? "实时流中 · 已分享给手机" : "实时流中"}
                      {mjpeg.fps ? ` · ${mjpeg.fps} 帧/秒` : ""}
                    </span>
                  </div>
                )}
                {mjpeg.isStreaming && mjpeg.resolution && (
                  <div className="camera-overlay camera-overlay--bottom">
                    <span className="camera-meta-chip" id="camera-resolution">
                      {mjpeg.resolution.width} × {mjpeg.resolution.height}
                    </span>
                  </div>
                )}
              </>
            ) : (
              <>
                {frame?.data_url ? (
                  <div
                    className="camera-stage-pan"
                    style={
                      zoomState.scale > ZOOM_MIN
                        ? { transform: `translate(${zoomState.x}px, ${zoomState.y}px) scale(${zoomState.scale})` }
                        : undefined
                    }
                  >
                    <CameraFrame
                      src={frame.data_url}
                      alt={`${activeDevice?.title || "小智设备"} 摄像头画面`}
                      transform={imgTransform}
                    />
                  </div>
                ) : (
                  <div className="camera-placeholder" id="camera-placeholder">
                    <Camera size={36} aria-hidden="true" />
                    <strong>
                      {isWaitingFrame
                        ? "正在等小智拍照并传回画面…"
                        : effectiveCanCapture
                          ? "点上方「抓拍」看当前画面"
                          : "暂无摄像头画面"}
                    </strong>
                    <span>
                      {effectiveCanCapture
                        ? "画面只在局域网内传回本机，不用模型额度；进入本页不会自动开摄像头。对小智说「拍一下看看」时，照片和回答也会显示在这里。"
                        : disabledHint || "请先连接带摄像头的小智设备（如立创实战派 ESP32-S3）。"}
                    </span>
                  </div>
                )}
                {(frame || autoRefresh) && (
                  <div className="camera-overlay camera-overlay--top">
                    {frame ? (
                      <span className={`ob-pill ${TONE_CLASS[sourceBadge.tone] || TONE_CLASS.off}`} id="camera-source-pill">
                        {sourceBadge.label}
                      </span>
                    ) : <span />}
                    {autoRefresh && (
                      <span
                        className="ob-pill ob-pill--ok"
                        id="camera-live-pill"
                        title="小智固件只有拍照没有视频流：连续刷新是一张接一张抓拍，帧率取决于小智拍照和上传的速度"
                      >
                        连续刷新中{fpsView ? ` · ${fpsView.text}` : ""}
                      </span>
                    )}
                  </div>
                )}
                {frame && (
                  <div className="camera-overlay camera-overlay--bottom">
                    <span className="camera-meta-chip" id="camera-resolution">
                      {frame.width} × {frame.height}
                    </span>
                    <span className="camera-meta-chip">{formatBytes(frame.size_bytes || 0)}</span>
                    <span className="camera-meta-chip">抓拍于 {formatCaptureTime(frame.captured_at)}</span>
                  </div>
                )}
              </>
            )}
            {overlayMode !== "off" && (
              <svg
                className="camera-guide-overlay"
                id="camera-guide-overlay"
                data-mode={overlayMode}
                viewBox="0 0 100 100"
                preserveAspectRatio="none"
                aria-hidden="true"
              >
                {overlayMode === "crosshair" ? (
                  <>
                    <line x1="50" y1="0" x2="50" y2="100" />
                    <line x1="0" y1="50" x2="100" y2="50" />
                  </>
                ) : (
                  <>
                    <line x1="33.33" y1="0" x2="33.33" y2="100" />
                    <line x1="66.67" y1="0" x2="66.67" y2="100" />
                    <line x1="0" y1="33.33" x2="100" y2="33.33" />
                    <line x1="0" y1="66.67" x2="100" y2="66.67" />
                  </>
                )}
              </svg>
            )}
          </div>

          {isXiaozhiSource && frame?.source === "voice" && (frame.question || frame.summary) && (
            <div className="camera-voice-qa" id="camera-voice-qa">
              {frame.question && (
                <div className="camera-qa-row">
                  <span className="camera-qa-label">语音提问</span>
                  <p>{frame.question}</p>
                </div>
              )}
              {frame.summary && (
                <div className="camera-qa-row">
                  <span className="camera-qa-label">视觉回答</span>
                  <p>{frame.summary}</p>
                </div>
              )}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}

export default CameraPage;
