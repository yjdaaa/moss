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
  X,
} from "lucide-react";
import { createPollRunner } from "../pollGuard.js";
import { offerDrawReference } from "../drawReference.js";
import { exportFile } from "../saveFile.js";
import { voiceApi } from "../voiceApi.js";
import { requestVoiceGoto } from "../voiceFocus.js";
import { formatBytes, voiceErrorText } from "../voiceState.js";
import { captureVideoReferenceDataUrl, exportImageFramePng, exportVideoFramePng } from "../cameraFrame.js";
import { useUsbCamera } from "../useUsbCamera.js";
import {
  CAMERA_AUTO_GAP_MS,
  CAMERA_AUTO_INTERVAL_MS,
  CAMERA_FPS_WINDOW,
  CAMERA_FRAME_POLL_MS,
  CAMERA_SOURCE_USB,
  CAMERA_SOURCE_XIAOZHI,
  CAMERA_STATUS_POLL_MS,
  CAMERA_WINDOW_HIDDEN_EVENT,
  cameraDevicesView,
  cameraDownloadFilename,
  cameraEffectiveCaptureState,
  cameraFpsView,
  cameraFrameSourceView,
  cameraTransformValue,
  resolveInitialCameraSource,
  shouldAutoCaptureNext,
} from "../cameraState.js";

const VIEW_PREFS_KEY = "moss_camera_view_prefs";
const SOURCE_PREF_KEY = "moss_camera_source_v1";
const TONE_CLASS = {
  ok: "ob-pill--ok",
  info: "ob-pill--info",
  warn: "ob-pill--warn",
  bad: "ob-pill--bad",
  off: "ob-pill--off",
};

function readViewPrefs() {
  try {
    const raw = globalThis.localStorage?.getItem(VIEW_PREFS_KEY);
    if (!raw) return { mirror: false, flip180: false };
    const parsed = JSON.parse(raw);
    return {
      mirror: Boolean(parsed?.mirror),
      flip180: Boolean(parsed?.flip180),
    };
  } catch {
    return { mirror: false, flip180: false };
  }
}

function writeViewPrefs(next) {
  try {
    globalThis.localStorage?.setItem(VIEW_PREFS_KEY, JSON.stringify(next));
  } catch {
    // 存储受限时仅在当前会话生效
  }
}

function readSavedSource() {
  try {
    const raw = globalThis.localStorage?.getItem(SOURCE_PREF_KEY);
    return raw === CAMERA_SOURCE_USB || raw === CAMERA_SOURCE_XIAOZHI ? raw : "";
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

export function CameraPage({
  onNavigate,
  voiceMode = null,
  hasXiaozhi = true,
  isRemote = false,
  isAndroid = false,
}) {
  const [source, setSource] = useState(() =>
    resolveInitialCameraSource({
      savedSource: readSavedSource(),
      hasXiaozhi,
      usbSupported: !isRemote && !isAndroid,
    }),
  );
  const effectiveSource = hasXiaozhi ? source : CAMERA_SOURCE_USB;
  const isUsbSource = effectiveSource === CAMERA_SOURCE_USB;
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
  const [viewPrefs, setViewPrefs] = useState(() => readViewPrefs());
  const [fpsView, setFpsView] = useState(null);
  const [pageVisible, setPageVisible] = useState(() => (typeof document === "undefined" ? true : !document.hidden));
  const arrivalsRef = useRef([]);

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
    if (nextSource !== CAMERA_SOURCE_USB && nextSource !== CAMERA_SOURCE_XIAOZHI) return;
    if (nextSource === CAMERA_SOURCE_XIAOZHI && !hasXiaozhi) return;
    if (nextSource === effectiveSource) return;
    setActionError("");
    if (nextSource === CAMERA_SOURCE_USB) {
      captureReqIdRef.current += 1;
      activeFramePollRef.current?.invalidate?.();
      setCapturing(false);
      setAutoRefresh(false);
    } else {
      usb.stop();
    }
    setSource(nextSource);
    writeSavedSource(nextSource);
  }, [effectiveSource, hasXiaozhi, usb]);

  const handleSourceTabKeyDown = useCallback((event, currentTab) => {
    if (!hasXiaozhi) return;
    const order = [CAMERA_SOURCE_USB, CAMERA_SOURCE_XIAOZHI];
    const index = order.indexOf(currentTab);
    if (index < 0) return;
    let nextIndex = -1;
    if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
      nextIndex = (index + 1) % order.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = order.length - 1;
    }
    if (nextIndex < 0) return;
    event.preventDefault();
    const targetId = order[nextIndex] === CAMERA_SOURCE_USB ? "camera-source-usb" : "camera-source-xiaozhi";
    document.getElementById(targetId)?.focus();
  }, [hasXiaozhi]);

  const selectedUsbDeviceMissing = Boolean(
    usb.selectedDeviceId
    && !usb.devices.some((dev) => dev.deviceId === usb.selectedDeviceId),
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
    dismissedErrorSeqRef.current = frameMeta?.error_seq ?? dismissedErrorSeqRef.current;
    setActionError("");
    setStatusError("");
    setFrameMeta((prev) => (prev ? { ...prev, last_error: null } : prev));
  }, [isUsbSource, usb, frameMeta?.error_seq]);

  const hasExportableFrame = isUsbSource ? usb.isLive : Boolean(frame?.data_url);

  const handleDownloadFrame = useCallback(async () => {
    if (!hasExportableFrame || savingFrame) return;
    setSavingFrame(true);
    setActionError("");
    try {
      if (isUsbSource) {
        const { blob } = await exportVideoFramePng(usb.videoRef.current, viewPrefs);
        const filename = cameraDownloadFilename(null, usb.activeDeviceLabel || "本机摄像头", "image/png");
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
  }, [hasExportableFrame, savingFrame, isUsbSource, usb.videoRef, usb.activeDeviceLabel, viewPrefs, frame, activeDevice?.title]);

  const handleOfferDrawReference = useCallback(() => {
    if (!onNavigate || !hasExportableFrame) return;
    setActionError("");
    try {
      if (isUsbSource) {
        const { dataUrl } = captureVideoReferenceDataUrl(usb.videoRef.current);
        offerDrawReference({
          dataUrl,
          mirror: Boolean(viewPrefs.mirror),
          flip180: Boolean(viewPrefs.flip180),
          device: usb.activeDeviceLabel || "本机摄像头",
          temporary: true,
        });
      } else {
        offerDrawReference({
          dataUrl: frame.data_url,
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
    }
  }, [onNavigate, hasExportableFrame, isUsbSource, usb.videoRef, usb.activeDeviceLabel, viewPrefs.mirror, viewPrefs.flip180, frame, activeDevice?.title]);

  const handleClearFrame = useCallback(async () => {
    const targetId = selectedDeviceRef.current;
    if (!targetId) return;
    captureReqIdRef.current += 1;
    activeFramePollRef.current?.invalidate?.();
    dismissedErrorSeqRef.current = null;
    setCapturing(false);
    setAutoRefresh(false);
    setActionError("");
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
    setViewPrefs((prev) => {
      const next = { ...prev, [key]: !prev[key] };
      writeViewPrefs(next);
      return next;
    });
  }, []);

  const sourceBadge = cameraFrameSourceView(frame);
  const imgTransform = cameraTransformValue(viewPrefs);
  const displayError = isUsbSource
    ? (actionError || usb.error)
    : (actionError || frameMeta?.last_error || statusError);
  const effectiveCanCapture = captureState.canCapture;
  const disabledHint = captureState.disabledReason;

  const usbStatusPill = !usb.support.supported
    ? { label: "不支持", tone: TONE_CLASS.off }
    : usb.isLive
      ? { label: "实时预览中", tone: TONE_CLASS.ok }
      : usb.isStarting
        ? { label: "正在打开…", tone: TONE_CLASS.info }
        : usb.status === "error"
          ? { label: "连接异常", tone: TONE_CLASS.bad }
          : { label: "未启动", tone: TONE_CLASS.off };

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
          {hasXiaozhi && (
            <div className="camera-source-tabs" id="camera-source-tabs" role="tablist" aria-label="视频源">
              <button
                type="button"
                role="tab"
                id="camera-source-usb"
                aria-selected={isUsbSource}
                aria-controls="camera-source-panel-usb"
                tabIndex={isUsbSource ? 0 : -1}
                className={`camera-source-tab${isUsbSource ? " is-active" : ""}`}
                onClick={() => handleSelectSource(CAMERA_SOURCE_USB)}
                onKeyDown={(e) => handleSourceTabKeyDown(e, CAMERA_SOURCE_USB)}
              >
                <Video size={14} aria-hidden="true" />
                <span>本机摄像头</span>
              </button>
              <button
                type="button"
                role="tab"
                id="camera-source-xiaozhi"
                aria-selected={isXiaozhiSource}
                aria-controls="camera-source-panel-xiaozhi"
                tabIndex={isXiaozhiSource ? 0 : -1}
                className={`camera-source-tab${isXiaozhiSource ? " is-active" : ""}`}
                onClick={() => handleSelectSource(CAMERA_SOURCE_XIAOZHI)}
                onKeyDown={(e) => handleSourceTabKeyDown(e, CAMERA_SOURCE_XIAOZHI)}
              >
                <Camera size={14} aria-hidden="true" />
                <span>小智抓拍</span>
              </button>
            </div>
          )}

          {isUsbSource ? (
            <div
              className="camera-usb-panel"
              id={hasXiaozhi ? "camera-source-panel-usb" : "camera-usb-panel"}
              role={hasXiaozhi ? "tabpanel" : undefined}
              aria-labelledby={hasXiaozhi ? "camera-source-usb" : undefined}
            >
              <div id={hasXiaozhi ? "camera-usb-panel" : undefined}>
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
                <p className="camera-usb-note">
                  {usb.support.supported
                    ? "插上普通 USB 摄像头即可流畅看台面；打开本页不会自动启用，切页或收进托盘后自动停止释放。"
                    : usb.support.reason}
                </p>
              </div>
            </div>
          ) : (
            <div
              id="camera-source-panel-xiaozhi"
              role={hasXiaozhi ? "tabpanel" : undefined}
              aria-labelledby={hasXiaozhi ? "camera-source-xiaozhi" : undefined}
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
              ) : (
                <>
                  <button
                    type="button"
                    className="btn btn-hud-primary camera-capture-btn"
                    id="camera-capture-btn"
                    disabled={!effectiveCanCapture || isWaitingFrame}
                    onClick={() => void triggerCapture({ silent: false })}
                    title={
                      !effectiveCanCapture
                        ? disabledHint || "请先选择在线且支持拍照的小智设备"
                        : isWaitingFrame
                          ? "正在等待上一张照片传回"
                          : captureState.hasCameraTool === null
                            ? "正在同步设备能力清单；点击抓拍会自动触发同步并拍照"
                            : "让小智拍一张当前画面"
                    }
                  >
                    {isWaitingFrame ? (
                      <>
                        <RefreshCw size={15} className="spin" aria-hidden="true" />
                        <span>正在回传…</span>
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
                title={!hasExportableFrame ? (isUsbSource ? "请先开始预览" : "请先抓拍一张画面") : "保存当前画面为 PNG（含当前镜像与旋转方向）"}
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
                      ? (isUsbSource ? "请先开始预览，再垫入创作画板作摆位参考" : "请先抓拍一张画面，再垫入创作画板作摆位参考")
                      : isUsbSource
                        ? "设为创作画板的临时参考底图（不参与雕刻、不自动存盘；开刻前用“走边框”核对）"
                        : "设为创作画板的参考底图（只作摆位参考、不参与雕刻；照片未与激光平台标定，开刻前用“走边框”核对）"
                  }
                  disabled={!hasExportableFrame}
                  onClick={handleOfferDrawReference}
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

          <div className="camera-viewport" id="camera-viewport">
            {isUsbSource ? (
              <>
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
            ) : (
              <>
                {frame?.data_url ? (
                  <CameraFrame
                    src={frame.data_url}
                    alt={`${activeDevice?.title || "小智设备"} 摄像头画面`}
                    transform={imgTransform}
                  />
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
