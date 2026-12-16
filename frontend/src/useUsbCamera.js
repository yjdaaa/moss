import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  CAMERA_WINDOW_HIDDEN_EVENT,
  normalizeVideoInputDevices,
  usbCameraErrorText,
  usbCameraSupportView,
} from "./cameraState.js";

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

function buildVideoConstraints(deviceId, strictFramerate = true) {
  const video = strictFramerate
    ? {
        width: { ideal: 1280 },
        height: { ideal: 720 },
        frameRate: { ideal: 30, max: 30 },
      }
    : {};
  if (deviceId) {
    video.deviceId = { exact: deviceId };
  }
  return {
    audio: false,
    video: Object.keys(video).length > 0 ? video : true,
  };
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
  const [status, setStatus] = useState("idle"); // idle | starting | live | error
  const [devices, setDevices] = useState([]);
  const [selectedDeviceId, setSelectedDeviceId] = useState("");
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
  const selectedDeviceRef = useRef("");
  const statusRef = useRef("idle");
  const vfcIdRef = useRef(null);
  const fpsWindowRef = useRef({ startedAt: 0, frames: 0 });
  const hideListenerRef = useRef({ required: false, ready: false, promise: null });

  activeRef.current = active;

  const setStatusSync = useCallback((next) => {
    statusRef.current = next;
    setStatus(next);
  }, []);

  useEffect(() => {
    selectedDeviceRef.current = selectedDeviceId;
  }, [selectedDeviceId]);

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
    fpsWindowRef.current = { startedAt: 0, frames: 0 };
  }, []);

  const refreshDevices = useCallback(async () => {
    const md = typeof navigator !== "undefined" ? navigator.mediaDevices : null;
    if (!md || typeof md.enumerateDevices !== "function") return null;
    enumGenRef.current += 1;
    const enumGen = enumGenRef.current;
    try {
      const list = normalizeVideoInputDevices(await md.enumerateDevices());
      if (!mountedRef.current || enumGenRef.current !== enumGen) {
        return null;
      }
      setDevices(list);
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
    if (!keepError) setError("");
    setNotice(reasonNotice || "");
  }, [cancelFpsLoop, setStatusSync]);

  const attachFpsLoop = useCallback((videoEl, gen) => {
    cancelFpsLoop();
    if (!videoEl || typeof videoEl.requestVideoFrameCallback !== "function") return;
    fpsWindowRef.current = { startedAt: 0, frames: 0 };
    const onFrame = (now) => {
      if (!mountedRef.current || reqGenRef.current !== gen || streamRef.current == null) {
        vfcIdRef.current = null;
        return;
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

  const start = useCallback(async (requestedDeviceId = undefined) => {
    if (!support.supported) {
      setError(support.reason || "当前环境不支持本机摄像头预览");
      setStatusSync("error");
      return false;
    }
    const targetId = requestedDeviceId !== undefined ? requestedDeviceId : selectedDeviceRef.current;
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

    // 桌面 Tauri 环境必须确认托盘停流监听已就绪，防止监听失败或竞态时窗口隐藏后继续采集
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
        setError("桌面托盘停流监听初始化失败，为保护隐私已阻止开启本机摄像头，请刷新页面或重启应用。");
        return false;
      }
    }

    let stream = null;
    try {
      const md = navigator.mediaDevices;
      try {
        stream = await md.getUserMedia(buildVideoConstraints(targetId, true));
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
          stream = await md.getUserMedia(buildVideoConstraints(targetId, false));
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
      }
      if (Number(settings.width) > 0 && Number(settings.height) > 0) {
        setResolution({ width: Math.round(settings.width), height: Math.round(settings.height) });
      }
      if (Number(settings.frameRate) > 0) {
        setFps(Math.round(settings.frameRate * 10) / 10);
      }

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
        setNotice("");
        setError("所选摄像头已断开连接，请检查 USB 接线后重新开始预览。");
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
  }, [attachFpsLoop, cancelFpsLoop, refreshDevices, setStatusSync, support]);

  const selectDevice = useCallback((nextId) => {
    const normalized = String(nextId || "");
    setSelectedDeviceId(normalized);
    selectedDeviceRef.current = normalized;
    if (statusRef.current === "live" || statusRef.current === "starting") {
      void start(normalized);
    }
  }, [start]);

  // 切离本机摄像头标签时立即停流释放设备
  useEffect(() => {
    if (!active && (statusRef.current === "live" || statusRef.current === "starting")) {
      stop();
    }
  }, [active, stop]);

  // 监听设备插拔（仅在 USB 源活跃且已授权或正在使用时刷新下拉列表，不自动开流）
  useEffect(() => {
    const md = typeof navigator !== "undefined" ? navigator.mediaDevices : null;
    if (!md || typeof md.addEventListener !== "function") return undefined;
    const handleDeviceChange = () => {
      if (!activeRef.current) return;
      if (
        devices.length > 0
        || Boolean(selectedDeviceRef.current)
        || statusRef.current === "live"
        || statusRef.current === "starting"
      ) {
        void refreshDevices();
      }
    };
    md.addEventListener("devicechange", handleDeviceChange);
    return () => {
      md.removeEventListener("devicechange", handleDeviceChange);
    };
  }, [devices.length, refreshDevices]);

  // 页面隐藏、离开、桌面收进托盘（moss:window-hidden）与组件卸载时立即停流释放摄像头
  useEffect(() => {
    mountedRef.current = true;
    const stopOnHide = () => {
      const wasActive = statusRef.current === "live" || statusRef.current === "starting";
      if (wasActive) {
        stop({ reasonNotice: "窗口已隐藏，已自动停止本机摄像头预览；需要查看时请重新点击「开始预览」。" });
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
    if (typeof window !== "undefined" && typeof window.__TAURI__?.event?.listen === "function") {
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
  }, [cancelFpsLoop, setStatusSync, stop]);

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
    selectedDeviceId,
    activeDeviceLabel,
    resolution,
    fps,
    error,
    notice,
    videoRef,
    start,
    stop,
    selectDevice,
    dismissError,
    syncVideoMetadata,
  };
}
