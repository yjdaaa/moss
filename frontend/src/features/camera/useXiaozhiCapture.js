import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPollRunner } from "../../shared/lib/pollGuard.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { voiceErrorText } from "../../shared/voice/voiceState.js";
import {
  CAMERA_AUTO_GAP_MS,
  CAMERA_AUTO_INTERVAL_MS,
  CAMERA_FPS_WINDOW,
  CAMERA_FRAME_POLL_MS,
  CAMERA_STATUS_POLL_MS,
  CAMERA_WINDOW_HIDDEN_EVENT,
  cameraDevicesView,
  cameraEffectiveCaptureState,
  cameraFpsView,
  shouldAutoCaptureNext,
} from "./cameraState.js";

/**
 * 小智抓拍采集生命周期 Hook：
 * - 仅在选中「小智抓拍」且页面可见时轮询内置语音状态与设备画面；
 * - 官方小智链路下阻断一切 `camera_frame` 轮询与自动抓拍并重置画面状态；
 * - 切源、切设备、收进托盘（`moss:window-hidden`）或卸载时立刻停止连续刷新并作废在途请求与轮询序号。
 */
export function useXiaozhiCapture({
  active = false,
  hasXiaozhi = true,
  voiceMode = null,
} = {}) {
  const [builtinStatus, setBuiltinStatus] = useState(null);
  const [statusError, setStatusError] = useState("");
  const [selectedDeviceId, setSelectedDeviceId] = useState("");
  const [frame, setFrame] = useState(null);
  const [frameMeta, setFrameMeta] = useState(null);
  const [capturing, setCapturing] = useState(false);
  const [autoRefresh, setAutoRefresh] = useState(false);
  const [actionError, setActionError] = useState("");
  const [startingServer, setStartingServer] = useState(false);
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

  useEffect(() => {
    mountedRef.current = true;
    const onVisibility = () => {
      if (typeof document !== "undefined") {
        setPageVisible(!document.hidden);
      }
    };
    const onWindowHidden = () => {
      setAutoRefresh(false);
    };
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onVisibility);
    }
    if (typeof window !== "undefined") {
      window.addEventListener(CAMERA_WINDOW_HIDDEN_EVENT, onWindowHidden);
    }
    let disposed = false;
    let unlistenTauri = null;
    if (typeof window !== "undefined" && window.__TAURI__?.event?.listen) {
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
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onVisibility);
      }
      if (typeof window !== "undefined") {
        window.removeEventListener(CAMERA_WINDOW_HIDDEN_EVENT, onWindowHidden);
      }
      if (unlistenTauri) unlistenTauri();
    };
  }, []);

  const stop = useCallback(() => {
    captureReqIdRef.current += 1;
    activeFramePollRef.current?.invalidate?.();
    setCapturing(false);
    setAutoRefresh(false);
    setActionError("");
  }, []);

  useEffect(() => {
    if (!hasXiaozhi || !active) {
      stop();
    }
  }, [hasXiaozhi, active, stop]);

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
    if (!hasXiaozhi || !active || !pageVisible) return undefined;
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
  }, [hasXiaozhi, active, pageVisible]);

  const isWaitingFrame = Boolean(capturing || frameMeta?.pending);

  useEffect(() => {
    if (!hasXiaozhi || !active || !selectedDeviceId || !pageVisible || isOfficialMode) {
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
  }, [hasXiaozhi, active, selectedDeviceId, isWaitingFrame, autoRefresh, pageVisible, isOfficialMode]);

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
    if (!hasXiaozhi || !active || !autoRefresh || !pageVisible || isOfficialMode || !autoGate.allow || capturing) {
      return undefined;
    }
    const elapsed = Date.now() - lastCaptureTriggeredAtRef.current;
    const waitMs = Math.max(CAMERA_AUTO_GAP_MS, CAMERA_AUTO_INTERVAL_MS - elapsed);
    const timer = setTimeout(() => {
      if (mountedRef.current && (typeof document === "undefined" || !document.hidden)) {
        void triggerCapture({ silent: true });
      }
    }, waitMs);
    return () => clearTimeout(timer);
  }, [hasXiaozhi, active, autoRefresh, pageVisible, isOfficialMode, autoGate.allow, capturing, frame?.seq, triggerCapture]);

  const toggleAuto = useCallback(() => {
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

  const clearFrame = useCallback(async () => {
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

  const startBuiltin = useCallback(async () => {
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

  const dismissError = useCallback(() => {
    dismissedErrorSeqRef.current = frameMeta?.error_seq ?? dismissedErrorSeqRef.current;
    setActionError("");
    setStatusError("");
    setFrameMeta((prev) => (prev ? { ...prev, last_error: null } : prev));
  }, [frameMeta?.error_seq]);

  const clearActionError = useCallback(() => {
    setActionError("");
  }, []);

  const error = actionError || frameMeta?.last_error || statusError;

  return {
    builtinStatus,
    view,
    isOfficialMode,
    effectiveLinkMode,
    selectedDeviceId,
    activeDevice,
    frame,
    frameMeta,
    capturing,
    isWaitingFrame,
    autoRefresh,
    captureState,
    autoGate,
    fpsView,
    startingServer,
    error,
    actionError,
    statusError,
    selectDevice: setSelectedDeviceId,
    triggerCapture,
    clearFrame,
    toggleAuto,
    startBuiltin,
    stop,
    dismissError,
    clearActionError,
  };
}
