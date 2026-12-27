import { useEffect, useRef, useState } from "react";
import { openTwinEventStream, postJson } from "../../api/client.js";
import { readUnifiedConnection } from "../../shared/device/deviceConnection.js";
import { TERMINAL_STATUSES } from "../../state/statusNormalize.js";
import { parseGrblStatusReport, resolveTwinChannelSyncState } from "./twinState.js";
import { recordControllerOverride } from "../../shared/engrave/workbenchParams.js";

/**
 * 纯函数订阅控制器：管理单条任务的 SSE 实时流与 1 秒轮询降级。
 * - `onDone` 到达但任务未终态（如 `send_result.running` 仍为真）时自动转轮询，不冻结状态；
 * - 流或轮询拉取失败时通过 `onProgressUnknown(true)` 明确上报，绝不拿旧进度冒充实时；
 * - 保留 `recordControllerOverride` 副作用，供开刻确认框提示非 100% 倍率。
 */
export function startTwinJobStreamSubscription({
  workflowId,
  openStream = openTwinEventStream,
  fetchStatus = (id) => postJson("/api/workflow", { action: "status", workflow_id: id }),
  readConnection = readUnifiedConnection,
  getConnectionStatus = null,
  recordOverride = recordControllerOverride,
  onUpdate,
  onTelemetry,
  onProgressUnknown,
  pollIntervalMs = 1000,
  doc = typeof document !== "undefined" ? document : null,
  setTimer = setTimeout,
  clearTimer = clearTimeout,
} = {}) {
  const id = String(workflowId || "").trim();
  if (!id) return () => {};

  let cancelled = false;
  let timer = null;
  let pollGen = 0;
  let sseHandle = null;
  let usingFallbackPoll = false;

  const canSyncTelemetry = () => {
    if (typeof getConnectionStatus !== "function") return true;
    return resolveTwinChannelSyncState(getConnectionStatus(), readConnection()).channelConnected;
  };

  const applyJobUpdate = (wf) => {
    if (!wf || cancelled) return false;
    onProgressUnknown?.(false);
    onUpdate?.(wf);
    if (wf.send_result?.last_status_report) {
      const parsed = parseGrblStatusReport(wf.send_result.last_status_report);
      recordOverride(wf.send_result.target || readConnection(), parsed);
      if (parsed.online && canSyncTelemetry()) {
        onTelemetry?.(parsed);
      }
    }
    if (wf.live_status?.raw && canSyncTelemetry()) {
      const parsed = parseGrblStatusReport(wf.live_status.raw);
      if (parsed.online) {
        onTelemetry?.(parsed);
      }
    }
    return Boolean(TERMINAL_STATUSES.has(wf.status) && !wf.send_result?.running);
  };

  const pollWorkflow = async () => {
    const myGen = ++pollGen;
    if (timer !== null) {
      clearTimer(timer);
      timer = null;
    }
    try {
      const res = await fetchStatus(id);
      if (cancelled || myGen !== pollGen) return;
      if (res?.ok && res.data?.success && res.data?.result) {
        if (applyJobUpdate(res.data.result)) return;
      } else {
        onProgressUnknown?.(true);
      }
    } catch {
      if (cancelled || myGen !== pollGen) return;
      onProgressUnknown?.(true);
    }
    if (!cancelled && myGen === pollGen && !doc?.hidden) {
      if (timer !== null) clearTimer(timer);
      timer = setTimer(pollWorkflow, pollIntervalMs);
    }
  };

  const startFallbackPoll = () => {
    if (cancelled || usingFallbackPoll) return;
    usingFallbackPoll = true;
    sseHandle?.close?.();
    sseHandle = null;
    void pollWorkflow();
  };

  sseHandle = openStream(id, {
    onReady: (data) => {
      applyJobUpdate(data);
    },
    onUpdate: (data) => {
      applyJobUpdate(data);
    },
    onDone: (data) => {
      // done 之后流即关闭；若此刻作业仍未终态（如 send_result.running 仍为 true），转轮询避免状态冻结
      if (!applyJobUpdate(data)) startFallbackPoll();
    },
    onError: () => {
      startFallbackPoll();
    },
  });

  const onVisibility = () => {
    if (!cancelled && !doc?.hidden && usingFallbackPoll) {
      void pollWorkflow();
    }
  };
  doc?.addEventListener?.("visibilitychange", onVisibility);

  return () => {
    cancelled = true;
    pollGen += 1;
    sseHandle?.close?.();
    sseHandle = null;
    if (timer !== null) {
      clearTimer(timer);
      timer = null;
    }
    doc?.removeEventListener?.("visibilitychange", onVisibility);
  };
}

/**
 * 任务实时下发进度订阅 hook：
 * - 优先走 SSE，断流或未终态关流自动退回 1 秒轮询；
 * - 读取不到最新进度时置位 `progressUnknown`，绝不拿旧数字冒充实时进度。
 */
export function useTwinJobStream({
  workflowId = "",
  enabled = false,
  enabledWhenRunning = false,
  initialStatus = "preview_ready",
  initialSendResult = null,
  getConnectionStatus = null,
  onTelemetry = null,
  onJobUpdate = null,
} = {}) {
  const [status, setStatus] = useState(initialStatus);
  const [sendResult, setSendResult] = useState(initialSendResult);
  const [telemetry, setTelemetry] = useState(null);
  const [progressUnknown, setProgressUnknown] = useState(false);

  const callbacksRef = useRef({ getConnectionStatus, onTelemetry, onJobUpdate });
  useEffect(() => {
    callbacksRef.current = { getConnectionStatus, onTelemetry, onJobUpdate };
  });

  // 切换任务时同步初始状态，避免把旧任务的进度带到新任务上
  const prevWorkflowIdRef = useRef(workflowId);
  useEffect(() => {
    if (prevWorkflowIdRef.current !== workflowId) {
      prevWorkflowIdRef.current = workflowId;
      setStatus(initialStatus);
      setSendResult(initialSendResult);
      setTelemetry(null);
      setProgressUnknown(false);
    }
  }, [workflowId, initialStatus, initialSendResult]);

  const isRunning = status === "sending" || status === "running" || Boolean(sendResult?.running);
  const shouldStream = Boolean(workflowId && (enabled || (enabledWhenRunning && isRunning)));

  useEffect(() => {
    if (!shouldStream) return undefined;
    return startTwinJobStreamSubscription({
      workflowId,
      getConnectionStatus: () => callbacksRef.current.getConnectionStatus?.(),
      onUpdate: (wf) => {
        if (wf.status) setStatus(wf.status);
        if (wf.send_result) setSendResult(wf.send_result);
        callbacksRef.current.onJobUpdate?.(wf);
      },
      onTelemetry: (parsed) => {
        setTelemetry((prev) => (prev?.raw === parsed.raw ? prev : parsed));
        callbacksRef.current.onTelemetry?.(parsed);
      },
      onProgressUnknown: (unknown) => {
        setProgressUnknown(Boolean(unknown));
      },
    });
  }, [shouldStream, workflowId]);

  return {
    status,
    setStatus,
    sendResult,
    setSendResult,
    telemetry,
    progressUnknown,
    isRunning,
  };
}
