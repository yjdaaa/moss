import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  createMjpegSession,
  forgetMjpegSettings,
  getMjpegSettings,
  openMjpegBinaryStream,
  saveMjpegSettings,
  stopMjpegSession,
} from "./cameraApi.js";
import {
  CAMERA_WINDOW_HIDDEN_EVENT,
  mjpegCapabilitiesView,
  mjpegErrorText,
} from "./cameraState.js";

async function decodeFrameBitmap(blob) {
  if (typeof createImageBitmap === "function") {
    const bitmap = await createImageBitmap(blob);
    return {
      source: bitmap,
      width: bitmap.width,
      height: bitmap.height,
      cleanup: () => bitmap.close?.(),
    };
  }
  const url = URL.createObjectURL(blob);
  try {
    const img = await new Promise((resolve, reject) => {
      const el = new Image();
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error("解码局域网视频帧失败"));
      el.src = url;
    });
    return {
      source: img,
      width: img.naturalWidth,
      height: img.naturalHeight,
      cleanup: () => URL.revokeObjectURL(url),
    };
  } catch (err) {
    URL.revokeObjectURL(url);
    throw err;
  }
}

/**
 * 局域网 MJPEG 摄像头代理生命周期 Hook（Phase 2 / r118）：
 * - 打开页面或切入标签绝不自动连接摄像头、绝不自动重连；
 * - 桌面端显式点击「连接」才创建 5 秒一次性会话并拉流；手机端显式点击「观看分享」才订阅；
 * - 切源、隐藏窗口、收进托盘（`moss:window-hidden`）、离页、卸载或改设置前立即停流并通知后端释放上游。
 */
export function useMjpegCamera({
  active = false,
  isDesktop = false,
  isRemote = false,
} = {}) {
  const capabilities = useMemo(
    () => mjpegCapabilitiesView({ desktop: isDesktop, remote: isRemote }),
    [isDesktop, isRemote],
  );

  const [status, setStatus] = useState("idle"); // idle | connecting | streaming | interrupted | error
  const [settings, setSettings] = useState(null);
  const [loadingSettings, setLoadingSettings] = useState(false);
  const [savingSettings, setSavingSettings] = useState(false);
  const [shareLan, setShareLan] = useState(false); // 仅限本次会话，绝不持久化
  const [resolution, setResolution] = useState(null); // { width, height } | null
  const [fps, setFps] = useState(null);
  const [hasFrame, setHasFrame] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  const canvasRef = useRef(null);
  const latestBlobRef = useRef(null);
  const pendingBlobRef = useRef(null);
  const decodingRef = useRef(false);
  const abortRef = useRef(null);
  const activeSessionIdRef = useRef("");
  const reqGenRef = useRef(0);
  const statusRef = useRef("idle");
  const mountedRef = useRef(true);
  const activeRef = useRef(active);
  const canConfigureRef = useRef(capabilities.canConfigure);
  const fpsWindowRef = useRef({ startedAt: 0, frames: 0 });
  const hideListenerRef = useRef({ required: false, ready: false, promise: null });

  activeRef.current = active;
  canConfigureRef.current = capabilities.canConfigure;

  const setStatusSync = useCallback((next) => {
    statusRef.current = next;
    setStatus(next);
  }, []);

  const clearCanvas = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (ctx) {
      ctx.clearRect(0, 0, canvas.width, canvas.height);
    }
  }, []);

  const stop = useCallback(({ reasonNotice = "", keepError = false, keepalive = false } = {}) => {
    reqGenRef.current += 1;
    const controller = abortRef.current;
    abortRef.current = null;
    if (controller) {
      try {
        controller.abort();
      } catch {
        // 忽略重复取消异常
      }
    }
    const sid = activeSessionIdRef.current;
    activeSessionIdRef.current = "";
    if (sid && canConfigureRef.current) {
      void stopMjpegSession(sid, { keepalive });
    }
    latestBlobRef.current = null;
    pendingBlobRef.current = null;
    decodingRef.current = false;
    fpsWindowRef.current = { startedAt: 0, frames: 0 };
    clearCanvas();
    statusRef.current = "idle";
    if (!mountedRef.current) return;
    setStatusSync("idle");
    setHasFrame(false);
    setResolution(null);
    setFps(null);
    if (!keepError) setError("");
    setNotice(reasonNotice || "");
  }, [clearCanvas, setStatusSync]);

  const loadSettings = useCallback(async () => {
    if (!capabilities.canConfigure) return null;
    setLoadingSettings(true);
    try {
      const next = await getMjpegSettings();
      if (mountedRef.current) {
        setSettings(next);
      }
      return next;
    } catch (err) {
      if (mountedRef.current) {
        setError(mjpegErrorText(err?.code, err?.message));
      }
      return null;
    } finally {
      if (mountedRef.current) {
        setLoadingSettings(false);
      }
    }
  }, [capabilities.canConfigure]);

  // 仅桌面端在切入「局域网视频」标签时读取已保存配置（绝不自动建连摄像头）
  useEffect(() => {
    if (!active || !capabilities.canConfigure) return;
    void loadSettings();
  }, [active, capabilities.canConfigure, loadSettings]);

  const drainDecodeQueue = useCallback((gen) => {
    if (decodingRef.current) return;
    const nextBlob = pendingBlobRef.current;
    if (!nextBlob) return;
    pendingBlobRef.current = null;
    decodingRef.current = true;

    void decodeFrameBitmap(nextBlob)
      .then((decoded) => {
        try {
          if (
            !mountedRef.current
            || reqGenRef.current !== gen
            || !activeRef.current
            || abortRef.current === null
            || (statusRef.current !== "connecting" && statusRef.current !== "streaming")
          ) {
            return;
          }
          const canvas = canvasRef.current;
          if (!canvas) return;
          if (canvas.width !== decoded.width || canvas.height !== decoded.height) {
            canvas.width = decoded.width;
            canvas.height = decoded.height;
          }
          const ctx = canvas.getContext("2d");
          if (ctx) {
            ctx.drawImage(decoded.source, 0, 0, decoded.width, decoded.height);
          }
          latestBlobRef.current = nextBlob;
          setHasFrame(true);
          if (statusRef.current !== "streaming") {
            setStatusSync("streaming");
          }
          setResolution((prev) =>
            prev && prev.width === decoded.width && prev.height === decoded.height
              ? prev
              : { width: decoded.width, height: decoded.height },
          );
          const now = typeof performance !== "undefined" ? performance.now() : Date.now();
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
                setFps(Math.min(60, Math.round(measured * 10) / 10));
              }
              win.startedAt = now;
              win.frames = 0;
            }
          }
        } finally {
          decoded.cleanup();
        }
      })
      .catch(() => {
        // 单帧解码异常忽略，保持等待后续有效帧
      })
      .finally(() => {
        decodingRef.current = false;
        if (mountedRef.current && reqGenRef.current === gen && pendingBlobRef.current) {
          drainDecodeQueue(gen);
        }
      });
  }, [setStatusSync]);

  const saveConfig = useCallback(async ({ url, credentials }) => {
    if (!capabilities.canConfigure) return null;
    stop();
    setSavingSettings(true);
    setError("");
    setNotice("");
    try {
      let expectedRevision = settings?.revision;
      if (expectedRevision == null) {
        const fresh = await getMjpegSettings();
        expectedRevision = fresh?.revision ?? 0;
      }
      const next = await saveMjpegSettings({
        expectedRevision,
        url,
        credentials,
      });
      if (mountedRef.current) {
        setSettings(next);
        setNotice("已保存局域网视频设置，点击上方「连接」开始观看。");
      }
      return next;
    } catch (err) {
      if (mountedRef.current) {
        setError(mjpegErrorText(err?.code, err?.message));
        if (err?.code === "camera_config_changed") {
          void loadSettings();
        }
      }
      return null;
    } finally {
      if (mountedRef.current) {
        setSavingSettings(false);
      }
    }
  }, [capabilities.canConfigure, stop, settings?.revision, loadSettings]);

  const forgetConfig = useCallback(async () => {
    if (!capabilities.canConfigure) return null;
    stop();
    setSavingSettings(true);
    setError("");
    setNotice("");
    try {
      let expectedRevision = settings?.revision;
      if (expectedRevision == null) {
        const fresh = await getMjpegSettings();
        expectedRevision = fresh?.revision ?? 0;
      }
      const next = await forgetMjpegSettings({ expectedRevision });
      if (mountedRef.current) {
        setSettings(next);
        setShareLan(false);
        setNotice("已清除局域网视频地址与已保存凭据。");
      }
      return next;
    } catch (err) {
      if (mountedRef.current) {
        setError(mjpegErrorText(err?.code, err?.message));
        if (err?.code === "camera_config_changed") {
          void loadSettings();
        }
      }
      return null;
    } finally {
      if (mountedRef.current) {
        setSavingSettings(false);
      }
    }
  }, [capabilities.canConfigure, stop, settings?.revision, loadSettings]);

  const connect = useCallback(async () => {
    if (!capabilities.available) {
      setError("当前环境不支持局域网视频流观看。");
      setStatusSync("error");
      return false;
    }
    // 先清理旧连接，严禁并发多条拉流
    stop();
    reqGenRef.current += 1;
    const gen = reqGenRef.current;

    setStatusSync("connecting");
    setError("");
    setNotice("");
    setResolution(null);
    setFps(null);
    setHasFrame(false);

    // 桌面端确认托盘停流监听就绪（与 USB 保持一致的 fail-closed 保护）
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
        if (mountedRef.current && reqGenRef.current === gen) {
          setStatusSync("idle");
        }
        return false;
      }
      if (!hideListenerRef.current.ready) {
        setStatusSync("error");
        setError("桌面托盘停流监听初始化失败，为保护隐私已阻止连接局域网视频，请刷新页面或重启应用。");
        return false;
      }
    }

    let sessionId = "";
    if (capabilities.canConfigure) {
      try {
        const current = settings || (await getMjpegSettings());
        if (!mountedRef.current || reqGenRef.current !== gen || !activeRef.current) {
          if (mountedRef.current && reqGenRef.current === gen) {
            setStatusSync("idle");
          }
          return false;
        }
        if (current && !settings) {
          setSettings(current);
        }
        if (!current?.configured || current?.corrupted) {
          setStatusSync("error");
          setError(current?.warning || "请先填写并保存局域网视频地址后再点击「连接」。");
          return false;
        }
        const created = await createMjpegSession({
          expectedRevision: current.revision,
          shareLan,
        });
        if (!mountedRef.current || reqGenRef.current !== gen || !activeRef.current) {
          if (created?.session_id) void stopMjpegSession(created.session_id);
          if (mountedRef.current && reqGenRef.current === gen) {
            setStatusSync("idle");
          }
          return false;
        }
        sessionId = created.session_id;
        activeSessionIdRef.current = sessionId;
      } catch (err) {
        if (!mountedRef.current || reqGenRef.current !== gen) return false;
        setStatusSync("error");
        setError(mjpegErrorText(err?.code, err?.message));
        if (err?.code === "camera_config_changed") {
          void loadSettings();
        }
        return false;
      }
    }

    const controller = new AbortController();
    abortRef.current = controller;

    void openMjpegBinaryStream({
      mode: capabilities.canConfigure ? "desktop" : "lan",
      sessionId,
      signal: controller.signal,
      onConnected: () => {
        if (!mountedRef.current || reqGenRef.current !== gen) return;
        setStatusSync("streaming");
      },
      onFrame: (blob) => {
        if (!mountedRef.current || reqGenRef.current !== gen) return;
        // 丢弃解码期间积压的旧帧，始终保持最新画面低延迟
        pendingBlobRef.current = blob;
        drainDecodeQueue(gen);
      },
      onError: (err) => {
        if (!mountedRef.current || reqGenRef.current !== gen) return;
        // 立刻推进代次，确保任何在途 createImageBitmap 解码回调无法把状态覆写回 streaming 或重绘旧帧
        reqGenRef.current += 1;
        decodingRef.current = false;
        const sid = activeSessionIdRef.current;
        activeSessionIdRef.current = "";
        if (sid && capabilities.canConfigure) {
          void stopMjpegSession(sid);
        }
        abortRef.current = null;
        latestBlobRef.current = null;
        pendingBlobRef.current = null;
        clearCanvas();
        setHasFrame(false);
        setResolution(null);
        setFps(null);
        const wasLive = statusRef.current === "streaming";
        setStatusSync(wasLive ? "interrupted" : "error");
        setError(mjpegErrorText(err?.code, err?.message));
      },
      onClose: ({ aborted }) => {
        if (!mountedRef.current || reqGenRef.current !== gen) return;
        // 立刻推进代次，杜绝断流/令牌吊销后在途解码帧残留或复活绿灯状态
        reqGenRef.current += 1;
        decodingRef.current = false;
        activeSessionIdRef.current = "";
        abortRef.current = null;
        latestBlobRef.current = null;
        pendingBlobRef.current = null;
        clearCanvas();
        setHasFrame(false);
        setResolution(null);
        setFps(null);
        if (aborted) {
          setStatusSync("idle");
        } else {
          setStatusSync("interrupted");
          setError(
            capabilities.canConfigure
              ? "局域网视频流已中断，请检查推流设备后手动点击「重新连接」。"
              : "电脑端已停止分享或断开视频流，需要时请重新点击「观看分享」。",
          );
        }
      },
    });
    return true;
  }, [
    capabilities.available,
    capabilities.canConfigure,
    stop,
    settings,
    shareLan,
    loadSettings,
    drainDecodeQueue,
    clearCanvas,
    setStatusSync,
  ]);

  // 切离「局域网视频」标签时立刻断流并释放上游
  useEffect(() => {
    if (!active) {
      stop();
    }
  }, [active, stop]);

  // 页面隐藏、收进托盘、离开页面或卸载时立即断流（不自动重连）
  useEffect(() => {
    mountedRef.current = true;
    const stopForHidden = (reasonNotice, keepalive = false) => {
      if (statusRef.current === "connecting" || statusRef.current === "streaming") {
        stop({ reasonNotice, keepalive });
      }
    };
    const onVisibility = () => {
      if (document.hidden) {
        stopForHidden("页面已切到后台，已自动断开局域网视频以释放设备资源。");
      }
    };
    const onPageHide = () => {
      stopForHidden("", true);
    };
    const onWindowHidden = () => {
      stopForHidden("窗口已收进系统托盘，已自动断开局域网视频。");
    };

    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("pagehide", onPageHide);
    window.addEventListener(CAMERA_WINDOW_HIDDEN_EVENT, onWindowHidden);

    let disposed = false;
    let unlistenTauri = null;
    if (capabilities.canConfigure && window.__TAURI__?.event?.listen) {
      hideListenerRef.current = { required: true, ready: false, promise: null };
      const listenPromise = Promise.resolve(
        window.__TAURI__.event.listen(CAMERA_WINDOW_HIDDEN_EVENT, onWindowHidden),
      )
        .then((unlisten) => {
          if (disposed) {
            unlisten();
          } else {
            unlistenTauri = unlisten;
            hideListenerRef.current = { required: true, ready: true, promise: null };
          }
        })
        .catch(() => {
          hideListenerRef.current = { required: true, ready: false, promise: null };
          if (!disposed) {
            stopForHidden("桌面托盘停流监听失效，已自动断开局域网视频。");
          }
        });
      hideListenerRef.current.promise = listenPromise;
    } else {
      hideListenerRef.current = { required: false, ready: true, promise: null };
    }

    return () => {
      disposed = true;
      mountedRef.current = false;
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("pagehide", onPageHide);
      window.removeEventListener(CAMERA_WINDOW_HIDDEN_EVENT, onWindowHidden);
      if (unlistenTauri) unlistenTauri();
      stop({ keepalive: true });
    };
  }, [capabilities.canConfigure, stop]);

  const dismissError = useCallback(() => {
    setError("");
    if (statusRef.current === "error" || statusRef.current === "interrupted") {
      setStatusSync("idle");
    }
  }, [setStatusSync]);

  return {
    capabilities,
    status,
    isConnecting: status === "connecting",
    isStreaming: status === "streaming",
    isInterrupted: status === "interrupted",
    hasFrame,
    settings,
    loadingSettings,
    savingSettings,
    shareLan,
    setShareLan,
    resolution,
    fps,
    error,
    notice,
    canvasRef,
    latestBlobRef,
    loadSettings,
    saveConfig,
    forgetConfig,
    connect,
    stop,
    dismissError,
  };
}
