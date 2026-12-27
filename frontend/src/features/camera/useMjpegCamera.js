import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { isTauriHost } from "../../shared/api/authSession.js";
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

const MAX_CONSECUTIVE_DECODE_FAILURES = 5;
const CLIENT_FIRST_PAINT_TIMEOUT_MS = 10_000;
const RECONNECT_BACKOFF_MS = [2000, 4000, 8000];
const NON_RECONNECTABLE_CODES = new Set([
  "camera_address_blocked",
  "camera_credentials_require_https",
  "camera_not_configured",
  "camera_config_changed",
  "camera_auth_failed",
  "camera_tls_untrusted",
  "camera_sharing_disabled",
  "desktop_session_required",
  "lan_read_only",
  "host_shutting_down",
]);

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
  // B2：将“下一次连接的一次性授权勾选”与“当前在播会话的实际分享态”严格分离，绝不跨连接沿用
  const [shareLan, setShareLan] = useState(false);
  const [activeShareLan, setActiveShareLan] = useState(false);
  const [autoReconnect, setAutoReconnect] = useState(false);
  const [reconnectAttempt, setReconnectAttempt] = useState(0);
  const [resolution, setResolution] = useState(null); // { width, height } | null
  const [fps, setFps] = useState(null);
  const [hasFrame, setHasFrame] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  const canvasRef = useRef(null);
  const latestBlobRef = useRef(null);
  const pendingBlobRef = useRef(null);
  const decodingRef = useRef(false);
  const decodeFailuresRef = useRef(0);
  const firstPaintTimerRef = useRef(null);
  const reconnectTimerRef = useRef(null);
  const reconnectAttemptRef = useRef(0);
  const autoReconnectRef = useRef(false);
  const connectFnRef = useRef(null);
  const abortRef = useRef(null);
  const activeSessionIdRef = useRef("");
  const awaitingStopCloseRef = useRef(false);
  const shareLanRef = useRef(false);
  const reqGenRef = useRef(0);
  const statusRef = useRef("idle");
  const mountedRef = useRef(true);
  const activeRef = useRef(active);
  const canConfigureRef = useRef(capabilities.canConfigure);
  const fpsWindowRef = useRef({ startedAt: 0, frames: 0 });
  const hideListenerRef = useRef({ required: false, ready: false, promise: null });

  activeRef.current = active;
  canConfigureRef.current = capabilities.canConfigure;
  autoReconnectRef.current = autoReconnect;

  const setStatusSync = useCallback((next) => {
    statusRef.current = next;
    setStatus(next);
  }, []);

  const setShareLanSync = useCallback((next) => {
    const resolved = Boolean(next);
    shareLanRef.current = resolved;
    setShareLan(resolved);
  }, []);

  const clearTimers = useCallback(() => {
    if (firstPaintTimerRef.current) {
      clearTimeout(firstPaintTimerRef.current);
      firstPaintTimerRef.current = null;
    }
    if (reconnectTimerRef.current) {
      clearTimeout(reconnectTimerRef.current);
      reconnectTimerRef.current = null;
    }
  }, []);

  const clearCanvas = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (ctx) {
      ctx.clearRect(0, 0, canvas.width, canvas.height);
    }
  }, []);

  const stop = useCallback(({
    reasonNotice = "",
    keepError = false,
    keepalive = false,
    preserveShareConsent = false,
  } = {}) => {
    reqGenRef.current += 1;
    clearTimers();
    reconnectAttemptRef.current = 0;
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
    awaitingStopCloseRef.current = false;
    if (sid && canConfigureRef.current) {
      void stopMjpegSession(sid, { keepalive });
    }
    latestBlobRef.current = null;
    pendingBlobRef.current = null;
    decodingRef.current = false;
    decodeFailuresRef.current = 0;
    fpsWindowRef.current = { startedAt: 0, frames: 0 };
    clearCanvas();
    statusRef.current = "idle";
    if (!preserveShareConsent) {
      shareLanRef.current = false;
    }
    if (!mountedRef.current) return;
    setStatusSync("idle");
    setActiveShareLan(false);
    setReconnectAttempt(0);
    if (!preserveShareConsent) {
      setShareLan(false);
    }
    setHasFrame(false);
    setResolution(null);
    setFps(null);
    if (!keepError) setError("");
    setNotice(reasonNotice || "");
  }, [clearCanvas, clearTimers, setStatusSync]);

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

  const resetReconnectState = useCallback(() => {
    reconnectAttemptRef.current = 0;
    setReconnectAttempt(0);
  }, []);

  const failActiveStream = useCallback((gen, message, { interrupted = false, willRetry = false } = {}) => {
    if (!mountedRef.current || reqGenRef.current !== gen) return;
    reqGenRef.current += 1;
    clearTimers();
    const controller = abortRef.current;
    abortRef.current = null;
    if (controller) {
      try {
        controller.abort();
      } catch {
        // 忽略重复取消
      }
    }
    const sid = activeSessionIdRef.current;
    activeSessionIdRef.current = "";
    awaitingStopCloseRef.current = false;
    if (sid && canConfigureRef.current) {
      void stopMjpegSession(sid);
    }
    decodingRef.current = false;
    decodeFailuresRef.current = 0;
    latestBlobRef.current = null;
    pendingBlobRef.current = null;
    clearCanvas();
    shareLanRef.current = false;
    setActiveShareLan(false);
    setShareLan(false);
    setHasFrame(false);
    setResolution(null);
    setFps(null);
    if (!willRetry) {
      resetReconnectState();
    }
    setStatusSync(interrupted ? "interrupted" : "error");
    setError(message);
  }, [clearCanvas, clearTimers, resetReconnectState, setStatusSync]);

  const scheduleAutoReconnect = useCallback((prevErrorText) => {
    if (
      !mountedRef.current
      || !canConfigureRef.current
      || !activeRef.current
      || !autoReconnectRef.current
      || (typeof document !== "undefined" && document.hidden)
    ) {
      resetReconnectState();
      return false;
    }
    const nextIdx = reconnectAttemptRef.current;
    if (nextIdx >= RECONNECT_BACKOFF_MS.length) {
      resetReconnectState();
      return false;
    }
    const delayMs = RECONNECT_BACKOFF_MS[nextIdx];
    const nextAttempt = nextIdx + 1;
    reconnectAttemptRef.current = nextAttempt;
    setReconnectAttempt(nextAttempt);
    setNotice(
      `局域网视频意外中断，将在 ${Math.round(delayMs / 1000)} 秒后自动重连（第 ${nextAttempt}/${RECONNECT_BACKOFF_MS.length} 次；自动重连不会开启手机分享）…`,
    );
    setError(prevErrorText || "");
    const scheduledGen = reqGenRef.current;
    reconnectTimerRef.current = setTimeout(() => {
      reconnectTimerRef.current = null;
      if (
        !mountedRef.current
        || reqGenRef.current !== scheduledGen
        || !activeRef.current
        || !autoReconnectRef.current
        || (typeof document !== "undefined" && document.hidden)
      ) {
        return;
      }
      void connectFnRef.current?.({ isAutoReconnect: true });
    }, delayMs);
    return true;
  }, [resetReconnectState]);

  const drainDecodeQueue = useCallback((gen) => {
    if (reqGenRef.current !== gen || decodingRef.current) return;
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
          const ctx = canvas?.getContext("2d");
          if (!canvas || !ctx) {
            failActiveStream(gen, "浏览器画布上下文不可用，无法渲染局域网视频画面。");
            return;
          }
          if (canvas.width !== decoded.width || canvas.height !== decoded.height) {
            canvas.width = decoded.width;
            canvas.height = decoded.height;
          }
          ctx.drawImage(decoded.source, 0, 0, decoded.width, decoded.height);
          decodeFailuresRef.current = 0;
          if (firstPaintTimerRef.current) {
            clearTimeout(firstPaintTimerRef.current);
            firstPaintTimerRef.current = null;
          }
          reconnectAttemptRef.current = 0;
          setReconnectAttempt(0);
          setNotice("");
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
        if (!mountedRef.current || reqGenRef.current !== gen) return;
        decodeFailuresRef.current += 1;
        if (decodeFailuresRef.current >= MAX_CONSECUTIVE_DECODE_FAILURES) {
          failActiveStream(gen, "连续多帧视频画面解码失败，已自动断开连接。");
        }
      })
      .finally(() => {
        // 严禁旧代次回调修改新连接的串行解码锁或抢取新连接待解码帧（修复 I9）
        if (reqGenRef.current !== gen) return;
        decodingRef.current = false;
        if (mountedRef.current && pendingBlobRef.current) {
          drainDecodeQueue(gen);
        }
      });
  }, [failActiveStream, setStatusSync]);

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
        setShareLanSync(false);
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
  }, [capabilities.canConfigure, stop, settings?.revision, loadSettings, setShareLanSync]);

  const connect = useCallback(async ({ isAutoReconnect = false, settingsOverride = null } = {}) => {
    if (!capabilities.available) {
      setError("当前环境不支持局域网视频流观看。");
      setStatusSync("error");
      return false;
    }
    // 本次连接要消费的一次性分享授权：自动重连绝不沿用分享，并读实时 ref 防 saveConfig 后闭包陈旧
    const requestedShare = !isAutoReconnect && capabilities.canConfigure && Boolean(shareLanRef.current);
    const prevAttempt = isAutoReconnect ? reconnectAttemptRef.current : 0;
    stop({ preserveShareConsent: false });
    if (isAutoReconnect) {
      reconnectAttemptRef.current = prevAttempt;
      setReconnectAttempt(prevAttempt);
    }
    reqGenRef.current += 1;
    const gen = reqGenRef.current;

    setStatusSync("connecting");
    setActiveShareLan(false);
    setError("");
    setNotice(isAutoReconnect ? `正在自动重连（第 ${prevAttempt}/${RECONNECT_BACKOFF_MS.length} 次）…` : "");
    setResolution(null);
    setFps(null);
    setHasFrame(false);

    // 桌面端确认托盘停流监听就绪（宿主缺失 event.listen 或注册失败均 fail-closed，修复 I12）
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
          resetReconnectState();
          setStatusSync("idle");
        }
        return false;
      }
      if (!hideListenerRef.current.ready) {
        resetReconnectState();
        setStatusSync("error");
        setError("桌面托盘停流监听初始化失败（接口缺失或注册异常），为保护隐私已阻止连接局域网视频，请刷新页面或重启应用。");
        return false;
      }
    }

    let sessionId = "";
    if (capabilities.canConfigure) {
      try {
        const current = settingsOverride || settings || (await getMjpegSettings());
        if (!mountedRef.current || reqGenRef.current !== gen || !activeRef.current) {
          if (mountedRef.current && reqGenRef.current === gen) {
            resetReconnectState();
            setStatusSync("idle");
          }
          return false;
        }
        if (current && (settingsOverride || !settings)) {
          setSettings(current);
        }
        if (!current?.configured || current?.corrupted) {
          resetReconnectState();
          setStatusSync("error");
          setError(current?.warning || "请先填写并保存局域网视频地址后再点击「连接」。");
          return false;
        }
        const created = await createMjpegSession({
          expectedRevision: current.revision,
          shareLan: requestedShare,
        });
        if (!mountedRef.current || reqGenRef.current !== gen || !activeRef.current) {
          if (created?.session_id) void stopMjpegSession(created.session_id);
          if (mountedRef.current && reqGenRef.current === gen) {
            resetReconnectState();
            setStatusSync("idle");
          }
          return false;
        }
        sessionId = created.session_id;
        activeSessionIdRef.current = sessionId;
        setActiveShareLan(requestedShare);
      } catch (err) {
        if (!mountedRef.current || reqGenRef.current !== gen) return false;
        const errText = mjpegErrorText(err?.code, err?.message);
        setStatusSync("error");
        setActiveShareLan(false);
        setError(errText);
        if (err?.code === "camera_config_changed") {
          void loadSettings();
        }
        if (isAutoReconnect && !NON_RECONNECTABLE_CODES.has(err?.code)) {
          scheduleAutoReconnect(errText);
        } else {
          reconnectAttemptRef.current = 0;
          setReconnectAttempt(0);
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
        // 修复 I10：收到响应头后保持 connecting，直到第一帧真正绘制到画布才进入 streaming，并设置首帧绘制超时
        if (firstPaintTimerRef.current) {
          clearTimeout(firstPaintTimerRef.current);
        }
        firstPaintTimerRef.current = setTimeout(() => {
          firstPaintTimerRef.current = null;
          if (reqGenRef.current === gen && statusRef.current === "connecting") {
            failActiveStream(gen, "已建立视频连接但长时间未能解码首帧画面，已自动断开。");
          }
        }, CLIENT_FIRST_PAINT_TIMEOUT_MS);
      },
      onFrame: (blob) => {
        if (!mountedRef.current || reqGenRef.current !== gen) return;
        // 丢弃解码期间积压的旧帧，始终保持最新画面低延迟
        pendingBlobRef.current = blob;
        drainDecodeQueue(gen);
      },
      onError: (err) => {
        if (!mountedRef.current || reqGenRef.current !== gen) return;
        const wasLive = statusRef.current === "streaming";
        const errText = mjpegErrorText(err?.code, err?.message);
        const canRetry = (wasLive || isAutoReconnect) && !NON_RECONNECTABLE_CODES.has(err?.code);
        failActiveStream(gen, errText, { interrupted: wasLive, willRetry: canRetry });
        if (canRetry) {
          scheduleAutoReconnect(errText);
        }
      },
      onClose: ({ aborted }) => {
        if (!mountedRef.current || reqGenRef.current !== gen) return;
        const wasLive = statusRef.current === "streaming";
        if (aborted) {
          reqGenRef.current += 1;
          clearTimers();
          decodingRef.current = false;
          activeSessionIdRef.current = "";
          abortRef.current = null;
          latestBlobRef.current = null;
          pendingBlobRef.current = null;
          clearCanvas();
          resetReconnectState();
          setActiveShareLan(false);
          setShareLanSync(false);
          setHasFrame(false);
          setResolution(null);
          setFps(null);
          setStatusSync("idle");
          return;
        }
        const closeMsg = capabilities.canConfigure
          ? "局域网视频流已中断，请检查推流设备后手动点击「重新连接」。"
          : "电脑端已停止分享或断开视频流，需要时请重新点击「观看分享」。";
        const sid = activeSessionIdRef.current;
        if (capabilities.canConfigure && sid) {
          const closeGen = gen + 1;
          reqGenRef.current = closeGen;
          clearTimers();
          abortRef.current = null;
          activeSessionIdRef.current = "";
          decodingRef.current = false;
          decodeFailuresRef.current = 0;
          latestBlobRef.current = null;
          pendingBlobRef.current = null;
          clearCanvas();
          shareLanRef.current = false;
          setActiveShareLan(false);
          setShareLan(false);
          setHasFrame(false);
          setResolution(null);
          setFps(null);
          setStatusSync("interrupted");
          setError(closeMsg);
          awaitingStopCloseRef.current = true;
          void stopMjpegSession(sid).then((stopRes) => {
            if (!mountedRef.current || reqGenRef.current !== closeGen) return;
            awaitingStopCloseRef.current = false;
            const lastError = stopRes?.lastError || null;
            const finalMsg = lastError ? mjpegErrorText(lastError.code, lastError.message) : closeMsg;
            if (lastError) {
              setError(finalMsg);
            }
            const blocked = Boolean(lastError && NON_RECONNECTABLE_CODES.has(lastError.code));
            const canRetry = (wasLive || isAutoReconnect) && !blocked;
            if (canRetry) {
              scheduleAutoReconnect(finalMsg);
            } else {
              resetReconnectState();
            }
          });
          return;
        }
        const canRetry = wasLive || isAutoReconnect;
        failActiveStream(gen, closeMsg, { interrupted: true, willRetry: canRetry });
        if (canRetry) {
          scheduleAutoReconnect(closeMsg);
        }
      },
    });
    return true;
  }, [
    capabilities.available,
    capabilities.canConfigure,
    stop,
    settings,
    loadSettings,
    drainDecodeQueue,
    clearCanvas,
    clearTimers,
    failActiveStream,
    resetReconnectState,
    scheduleAutoReconnect,
    setShareLanSync,
    setStatusSync,
  ]);

  connectFnRef.current = connect;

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
      if (
        statusRef.current === "connecting"
        || statusRef.current === "streaming"
        || reconnectTimerRef.current !== null
        || awaitingStopCloseRef.current
      ) {
        stop({ reasonNotice, keepalive });
      } else {
        reqGenRef.current += 1;
        resetReconnectState();
        setShareLanSync(false);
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
    if (capabilities.canConfigure && isTauriHost()) {
      if (typeof window?.__TAURI__?.event?.listen === "function") {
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
        // 桌面 Tauri 宿主缺少 event.listen 接口时 fail-closed 禁止启动（修复 I12）
        hideListenerRef.current = { required: true, ready: false, promise: null };
      }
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
  }, [capabilities.canConfigure, stop, resetReconnectState, setShareLanSync]);

  const cancelAutoReconnect = useCallback(() => {
    if (reconnectAttemptRef.current > 0 && statusRef.current === "connecting") {
      stop();
      return;
    }
    if (reconnectTimerRef.current) {
      clearTimeout(reconnectTimerRef.current);
      reconnectTimerRef.current = null;
    }
    if (reconnectAttemptRef.current > 0) {
      resetReconnectState();
      setNotice("");
    }
  }, [resetReconnectState, stop]);

  const setAutoReconnectSafe = useCallback((enabled) => {
    const next = Boolean(enabled);
    autoReconnectRef.current = next;
    setAutoReconnect(next);
    if (!next) {
      cancelAutoReconnect();
    }
  }, [cancelAutoReconnect]);

  const dismissError = useCallback(() => {
    cancelAutoReconnect();
    setError("");
    if (statusRef.current === "error" || statusRef.current === "interrupted") {
      setStatusSync("idle");
    }
  }, [cancelAutoReconnect, setStatusSync]);

  return {
    capabilities,
    status,
    isConnecting: status === "connecting",
    isStreaming: status === "streaming",
    isInterrupted: status === "interrupted",
    isReconnecting: reconnectAttempt > 0 && status !== "streaming",
    reconnectAttempt,
    maxReconnectAttempts: RECONNECT_BACKOFF_MS.length,
    autoReconnect,
    setAutoReconnect: setAutoReconnectSafe,
    cancelAutoReconnect,
    hasFrame,
    settings,
    loadingSettings,
    savingSettings,
    shareLan,
    activeShareLan,
    setShareLan: setShareLanSync,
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
