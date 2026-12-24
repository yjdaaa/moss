import React, { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Sparkles, X } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, fetchPreviewBlobUrl, getJson, postJson } from "../api/client.js";
import { hasDesktopSession } from "../authSession.js";
import { showAlert, showConfirm, showEstopResult } from "../appDialog.js";
import { isTopmostModalBackdrop } from "./AppDialog.jsx";
import { useModalFocusTrap } from "./useModalFocusTrap.js";
import { currentEstopRun, onEmergencyStop } from "../estopBus.js";
import { claimEstopContext, estopTargetFromDescription, stopPageTarget } from "../globalEstop.js";
import { sendEstopRequest, trackEstop, useEstopAbandon } from "../usePageEstop.js";
import { extractWorkflowInfo, TERMINAL_STATUSES } from "../state/statusNormalize.js";
import { SITE_CHECK_TEXT, approvalPendingMessage, isApprovalRequiredResponse, workflowDetails } from "../approvalState.js";
import {
  buildConfirmSendPayload,
  connectedChannelMismatchReason,
  extractConfirmSendWarnings,
  parseConfirmSendError,
} from "../confirmSend.js";
import {
  AI_PREVIEW_LOOKBACK_SECONDS,
  AI_PREVIEW_POLL_MS,
  aiOriginLabel,
  aiPreviewNotes,
  aiWorkflowStarted,
  canStartAiPreview,
  connectionView,
  framingRequest,
  framingShapeText,
  readFramingShape,
  originNote,
  pendingAiPreviews,
  savedConnectionForm,
  strictHintText,
} from "../aiPreviewState.js";
import { createSigGatedPoller } from "../pollGuard.js";
import { runExclusive } from "../workbenchParams.js";
import {
  DEVICE_CONNECTION_EVENT,
  resolveSoftLimitSendWarning,
} from "../deviceConnection.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import { formatDryRunConfirmNotice } from "../laserBenchPrompt.js";
import { OriginBadge, inferOriginKind } from "./OriginBadge.jsx";
import { SendOverlay } from "./SendOverlay.jsx";
import { VOICE_STRICT_CHANGED_EVENT, voiceApi } from "../voiceApi.js";
import { applyJobPoll, markStopRequested, jobSafetyNotice, startJobPolling } from "../approvalJobMonitor.js";

/**
 * 启动 AI 桌面预览窗轮询控制器（导出供单测验证 sig 为 null / 空闲未变 / 变化立即唤醒三类行为）。
 */
export function startAiPreviewCenterPolling({
  initialSig = null,
  since,
  dismissed,
  watched,
  getExternalTargets,
  getHasActiveJob,
  getPendingLen,
  onStartWatchedJob,
  onPendingList,
  postJsonFn = postJson,
  getJsonFn = getJson,
  setIntervalFn = setInterval,
  clearIntervalFn = clearInterval,
  doc = typeof document !== "undefined" ? document : null,
}) {
  let cancelled = false;
  const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
  const pollOpts = { signal: controller?.signal, timeoutMs: DEFAULT_READ_TIMEOUT_MS };
  const poller = createSigGatedPoller({
    initialSig,
    isIdle: () => getPendingLen() === 0 && watched.size === 0 && !getHasActiveJob(),
    fetchAndApply: async (isCurrent) => {
      const sharedTargets = getExternalTargets();
      const [recent, initialApprovals] = await Promise.all([
        postJsonFn("/api/workflow", { action: "recent" }, pollOpts),
        Array.isArray(sharedTargets) ? Promise.resolve(null) : getJsonFn("/v1/approvals?status=pending", pollOpts),
      ]);
      if (cancelled || !isCurrent() || !(recent.ok && recent.data?.success)) return false;
      const workflows = Array.isArray(recent.data.result?.workflows) ? recent.data.result.workflows : [];
      let approvals = initialApprovals;
      const latestShared = getExternalTargets();
      if (!approvals && Array.isArray(latestShared)) {
        const provisional = new Set(latestShared);
        const candidates = pendingAiPreviews(workflows, {
          since,
          dismissed,
          approvalTargets: provisional,
        });
        if (candidates.some((record) => !watched.has(record.workflow_id))) {
          approvals = await getJsonFn("/v1/approvals?status=pending", pollOpts);
          if (cancelled || !isCurrent()) return false;
        }
      }
      const approvalTargets = approvals
        ? new Set(
            (approvals.ok && approvals.data?.success ? approvals.data.result?.approvals || [] : [])
              .map((item) => item?.target_record)
              .filter(Boolean),
          )
        : new Set(Array.isArray(getExternalTargets()) ? getExternalTargets() : []);
      // 进入严格模式审批的任务交给审批卡（含之后的发送进度），本窗口不再跟踪，避免两个进度窗
      approvalTargets.forEach((id) => watched.delete(id));
      for (const record of workflows) {
        if (!watched.has(record?.workflow_id) || getHasActiveJob()) continue;
        if (aiWorkflowStarted(record)) {
          const info = extractWorkflowInfo(record);
          watched.delete(record.workflow_id);
          onStartWatchedJob({
            kind: "workflow",
            id: record.workflow_id,
            status: info.status || "sending",
            progress: null,
            target: record.send_result?.target,
            ...(Array.isArray(record.send_result?.warnings) && record.send_result.warnings.length > 0
              ? { warnings: record.send_result.warnings }
              : {}),
          });
        } else if (record.status !== "preview_ready") {
          watched.delete(record.workflow_id);
        }
      }
      const list = pendingAiPreviews(workflows, { since, dismissed, approvalTargets });
      list.forEach((record) => watched.set(record.workflow_id, true));
      onPendingList(list);
      return true;
    },
  });
  void poller.sync();
  const timer = setIntervalFn(() => {
    if (doc?.hidden) return;
    void poller.tickInterval();
  }, AI_PREVIEW_POLL_MS);
  const onVisibility = () => {
    if (!doc?.hidden) void poller.sync();
  };
  doc?.addEventListener?.("visibilitychange", onVisibility);
  return {
    poller,
    stop: () => {
      cancelled = true;
      controller?.abort();
      poller.invalidate();
      clearIntervalFn(timer);
      doc?.removeEventListener?.("visibilitychange", onVisibility);
    },
  };
}

/**
 * AI 生成任务的桌面预览窗（2026-11-06 用户决定）：语音小智、小智接入点或网关（打字的 AI 客户端）
 * 生成雕刻任务后，在任何页面弹出刀路预览，用户勾选现场确认后点“同意开刻”才发送。
 * 严格模式关闭时用户也可以对小智口头确认；AI 开始发送后窗口切到发送进度（可取消后续发送 / 急停）。
 * 严格模式下 AI 口头确认只会生成审批，此时由全局审批卡处理，本窗口不重复弹出。
 * 只在桌面端（有桌面会话）工作。
 */
// `onWaitingChange(n)`：被“稍后再看”收起、当前不在屏幕上的待确认预览数（供全局悬浮小窗显示入口）；
// `reopenNonce` 变化时重新弹出被收起的预览。确认与发送仍只在本窗口完成。
export function AiPreviewCenter({
  pendingApprovalTargets = null,
  onWaitingChange = null,
  reopenNonce = 0,
  onOpenConnection = null,
  aiPreviewSig = null,
  connectionStatus = null,
  dryRunStatus = null,
} = {}) {
  const [pending, setPending] = useState([]);
  const [shown, setShown] = useState(null);
  const [hidden, setHidden] = useState(false);
  const [checked, setChecked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const [framingStatus, setFramingStatus] = useState("");
  const [previewUrl, setPreviewUrl] = useState("");
  const [strict, setStrict] = useState(null);
  const [connection, setConnection] = useState(() => connectionView(savedConnectionForm()));
  const [previewTargetKey, setPreviewTargetKey] = useState("");
  const [job, setJob] = useState(null);
  const dismissedRef = useRef(new Set());
  const watchedRef = useRef(new Map());
  const sinceRef = useRef(Math.floor(Date.now() / 1000) - AI_PREVIEW_LOOKBACK_SECONDS);
  const externalTargetsRef = useRef(pendingApprovalTargets);
  externalTargetsRef.current = pendingApprovalTargets;
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const backdropPressRef = useRef(false);
  const jobRef = useRef(null);
  jobRef.current = job;
  const connectionStatusRef = useRef(connectionStatus);
  connectionStatusRef.current = connectionStatus;
  const busyRef = useRef(busy);
  busyRef.current = busy;
  const actionFlowRef = useRef(false);
  const framingFlowRef = useRef(false);
  const sigRef = useRef(aiPreviewSig);
  sigRef.current = aiPreviewSig;
  const pendingLenRef = useRef(0);
  pendingLenRef.current = pending.length;
  const pollerRef = useRef(null);
  const enabled = hasDesktopSession();

  // 顶栏设备连接面板改了目标后实时同步，目标变化时要求重新勾选现场确认
  useEffect(() => {
    if (!enabled || typeof window === "undefined") return undefined;
    const syncConn = () => {
      const latestConn = connectionView(savedConnectionForm());
      setConnection((prev) => {
        if (
          prev.ready === latestConn.ready
          && prev.label === latestConn.label
          && prev.targetKey === latestConn.targetKey
        ) return prev;
        if (prev.ready && (prev.label !== latestConn.label || prev.targetKey !== latestConn.targetKey)) {
          setChecked(false);
        }
        return latestConn;
      });
    };
    window.addEventListener(DEVICE_CONNECTION_EVENT, syncConn);
    window.addEventListener("storage", syncConn);
    return () => {
      window.removeEventListener(DEVICE_CONNECTION_EVENT, syncConn);
      window.removeEventListener("storage", syncConn);
    };
  }, [enabled]);

  // 一旦 ApprovalCenter 同步到新的严格模式待批目标，立即从本窗口移交，杜绝双弹窗重叠
  useEffect(() => {
    if (!Array.isArray(pendingApprovalTargets) || pendingApprovalTargets.length === 0) return;
    const targetSet = new Set(pendingApprovalTargets);
    targetSet.forEach((id) => watchedRef.current.delete(id));
    setPending((previous) => {
      if (!previous.some((item) => targetSet.has(item.workflow_id))) return previous;
      return previous.filter((item) => !targetSet.has(item.workflow_id));
    });
  }, [pendingApprovalTargets]);

  // 轮询最近任务：空闲且摘要未变时跳过空转请求；后端查询出错返回 null 时照常每轮拉取；新的 AI 预览随 system/info 立即弹出
  useEffect(() => {
    if (!enabled) return undefined;
    const handle = startAiPreviewCenterPolling({
      initialSig: sigRef.current,
      since: sinceRef.current,
      dismissed: dismissedRef.current,
      watched: watchedRef.current,
      getExternalTargets: () => externalTargetsRef.current,
      getHasActiveJob: () => Boolean(jobRef.current),
      getPendingLen: () => pendingLenRef.current,
      onStartWatchedJob: (nextJob) => setJob(nextJob),
      onPendingList: (list) => {
        // 同步工作台 / 画板刚刚填写或切换的最新设备连接目标（若机器目标变化则要求重新勾选现场确认）
        const latestConn = connectionView(savedConnectionForm());
        setConnection((prev) => {
          if (
            prev.ready === latestConn.ready
            && prev.label === latestConn.label
            && prev.targetKey === latestConn.targetKey
          ) return prev;
          if (prev.ready && (prev.label !== latestConn.label || prev.targetKey !== latestConn.targetKey)) {
            setChecked(false);
          }
          return latestConn;
        });
        setPending((previous) => {
          if (list.length === 0 && previous.length === 0) return previous;
          if (list.some((record) => !previous.some((item) => item.workflow_id === record.workflow_id))) setHidden(false);
          if (
            list.length === previous.length &&
            list.every((record, idx) => record.workflow_id === previous[idx]?.workflow_id && record.status === previous[idx]?.status)
          ) {
            return previous;
          }
          return list;
        });
      },
    });
    pollerRef.current = handle.poller;
    return () => {
      pollerRef.current = null;
      handle.stop();
    };
  }, [enabled]);

  useEffect(() => {
    if (!enabled) return;
    void pollerRef.current?.updateSig(aiPreviewSig);
  }, [enabled, aiPreviewSig]);

  const shownIdRef = useRef("");
  shownIdRef.current = shown?.workflow_id || "";

  // 当前显示最新的一条；走边框/开刻在途（busy）或失败原因显示期间锁定当前任务，防止新预览插队导致回执串台
  useEffect(() => {
    if (busy) return;
    if (failure && pending.some((item) => item.workflow_id === shown?.workflow_id)) return;
    const next = pending[0] || null;
    if (next?.workflow_id === shown?.workflow_id) {
      if (next) setShown(next);
      return;
    }
    setShown(next);
    setChecked(false);
    setFailure("");
    setFramingStatus("");
    if (next) {
      const initConn = connectionView(savedConnectionForm());
      setConnection(initConn);
      setPreviewTargetKey(initConn.targetKey);
      voiceApi
        .status()
        .then((status) => setStrict(typeof status?.strict?.enabled === "boolean" ? status.strict.enabled : null))
        .catch(() => setStrict(null));
    } else {
      setPreviewTargetKey("");
    }
  }, [pending, shown?.workflow_id, failure, busy]);

  useEffect(() => {
    const onStrictChanged = (event) => {
      if (typeof event?.detail?.enabled === "boolean") {
        setStrict(event.detail.enabled);
      }
    };
    window.addEventListener(VOICE_STRICT_CHANGED_EVENT, onStrictChanged);
    return () => window.removeEventListener(VOICE_STRICT_CHANGED_EVENT, onStrictChanged);
  }, []);

  // 刀路预览图：只在预览图路径变化时重新加载（同一任务的记录刷新不重复下载）
  const shownPreviewPath = shown ? workflowDetails(shown).previewPath : null;
  useEffect(() => {
    let cancelled = false;
    let blobUrl = "";
    setPreviewUrl("");
    const path = shownPreviewPath;
    if (path) {
      (async () => {
        blobUrl = await fetchPreviewBlobUrl(path);
        if (cancelled) {
          if (blobUrl) URL.revokeObjectURL(blobUrl);
          return;
        }
        setPreviewUrl(blobUrl);
      })();
    }
    return () => {
      cancelled = true;
      if (blobUrl) URL.revokeObjectURL(blobUrl);
    };
  }, [shownPreviewPath]);

  const forget = useCallback((workflowId) => {
    dismissedRef.current.add(workflowId);
    setFailure("");
    setPending((list) => list.filter((item) => item.workflow_id !== workflowId));
  }, []);

  // 已连接的是另一通道（工作台只点了另一张通道卡）：所选通道没握手过，开刻与走边框都不能发过去（2026-12-11）
  const connectedElsewhereMessage = (label) =>
    connectedChannelMismatchReason(connectionStatusRef.current, savedConnectionForm(), {
      selectedLabel: label,
      hint: "；请在工作台切回已连接的通道，或先连接所选通道",
    });

  const handleStart = async () => {
    if (busyRef.current) return undefined;
    return runExclusive(actionFlowRef, async () => {
      if (isExternalMachineBusy(connectionStatusRef.current, Boolean(jobRef.current))) {
        setFailure(externalMachineBusyReason(connectionStatusRef.current));
        return;
      }
      const liveConn = connectionView(savedConnectionForm());
      const liveTargetChanged = Boolean(previewTargetKey && liveConn.targetKey !== previewTargetKey);
      if (liveConn.label !== connection.label || liveConn.ready !== connection.ready || liveConn.targetKey !== connection.targetKey) {
        setConnection(liveConn);
      }
      if (liveTargetChanged) {
        setChecked(false);
        setFailure("连接目标已切换，这份预览可能绑定了旧设备的实测参数，请取消任务后重新生成预览（或切回原设备）。");
        return;
      }
      if (!liveConn.ready || liveConn.label !== connection.label) {
        setChecked(false);
        setFailure(liveConn.ready ? `目标设备已变更为 ${liveConn.label}，请重新核对并勾选确认后再开刻` : liveConn.label);
        return;
      }
      const elsewhereStart = connectedElsewhereMessage(liveConn.label);
      if (elsewhereStart) {
        setFailure(elsewhereStart);
        return;
      }
      if (!shown || !canStartAiPreview({ checked, busy: busyRef.current, targetReady: liveConn.ready, targetChanged: liveTargetChanged })) return;
      const record = shown;
      busyRef.current = true;
      setBusy(true);
      setFailure("");
      let res;
      try {
        res = await postJson(
          "/api/workflow",
          buildConfirmSendPayload(record.workflow_id, liveConn.payload),
        );
      } finally {
        busyRef.current = false;
        setBusy(false);
      }
      if (isApprovalRequiredResponse(res)) {
        setFailure(approvalPendingMessage(res, "开始加工"));
        return;
      }
      if (res.status === 0) {
        watchedRef.current.delete(record.workflow_id);
        forget(record.workflow_id);
        const canonicalTarget =
          liveConn.payload?.connection_mode === "serial"
            ? `${liveConn.payload.port}@${Number(liveConn.payload.baudrate) || 115200}`
            : liveConn.label;
        setJob({
          kind: "workflow",
          id: record.workflow_id,
          status: "sending",
          progress: null,
          target: canonicalTarget,
          connectionLost: true,
        });
        return;
      }
      if (!(res.ok && res.data?.success)) {
        const sendError = parseConfirmSendError(res, "没有开始加工，请检查设备连接后重试");
        if (sendError.kind === "preview_machine_mismatch") {
          setChecked(false);
        }
        setFailure(sendError.message);
        return;
      }
      watchedRef.current.delete(record.workflow_id);
      forget(record.workflow_id);
      const info = extractWorkflowInfo(res.data.result);
      const sendWarnings = extractConfirmSendWarnings(res);
      setJob({
        kind: "workflow",
        id: record.workflow_id,
        status: info.status || "sending",
        progress: null,
        target: res.data.result?.send_result?.target,
        ...(sendWarnings.length > 0 ? { warnings: sendWarnings } : {}),
      });
    });
  };

  // 先走边框（2026-11-06）：激光头从当前位置沿刀路范围绕一圈再回到起点，默认不出光；会移动机器，先确认（runExclusive 防连点重入）
  const handleFraming = () => {
    if (busyRef.current || actionFlowRef.current) return undefined;
    return runExclusive(framingFlowRef, framingFlow);
  };
  const framingFlow = async () => {
    if (isExternalMachineBusy(connectionStatusRef.current, Boolean(jobRef.current))) {
      setFailure(externalMachineBusyReason(connectionStatusRef.current));
      return;
    }
    const liveConn = connectionView(savedConnectionForm());
    if (liveConn.label !== connection.label || liveConn.ready !== connection.ready) {
      setConnection(liveConn);
    }
    const targetWorkflowId = shown?.workflow_id || "";
    const request = shown ? framingRequest(shown, liveConn.payload, { shape: readFramingShape() }) : null;
    if (!request || busyRef.current || actionFlowRef.current) return;
    const elsewhereFrame = connectedElsewhereMessage(liveConn.label);
    if (elsewhereFrame) {
      setFailure(elsewhereFrame);
      return;
    }
    const ok = await showConfirm(
      `目标设备：${liveConn.label}\n激光头会从当前位置出发，${framingShapeText(request)}绕一圈再回到原处，不出光。请确认机器周围没有障碍。`,
      { title: "先走边框", confirmText: "开始走边框", cancelText: "取消" },
    );
    if (!ok || shownIdRef.current !== targetWorkflowId || busyRef.current || actionFlowRef.current) return;
    const latestConn = connectionView(savedConnectionForm());
    if (!latestConn.ready || latestConn.label !== liveConn.label) {
      setConnection(latestConn);
      setFailure(latestConn.ready ? `确认期间目标设备已变更为 ${latestConn.label}，请核对后再走边框` : latestConn.label);
      return;
    }
    const elsewhereAfterConfirm = connectedElsewhereMessage(liveConn.label);
    if (elsewhereAfterConfirm) {
      setFailure(elsewhereAfterConfirm);
      return;
    }
    if (isExternalMachineBusy(connectionStatusRef.current, Boolean(jobRef.current))) {
      setFailure(externalMachineBusyReason(connectionStatusRef.current));
      return;
    }
    return runExclusive(actionFlowRef, async () => {
      if (busyRef.current) return;
      busyRef.current = true;
      setBusy(true);
      setFailure("");
      setFramingStatus("正在走边框（不出光）…顶栏急停可随时停止");
      let res;
      try {
        res = await postJson("/api/device/framing", request);
      } finally {
        busyRef.current = false;
        setBusy(false);
      }
      if (isApprovalRequiredResponse(res)) {
        setFramingStatus(approvalPendingMessage(res, "走边框"));
      } else if (res.ok && res.data?.success) {
        setFramingStatus(
          res.data?.result?.dry_run
            ? "走边框完成（空跑模式已拦截出光）：确认范围在木牌上后再开刻"
            : "走边框完成：确认范围在木牌上后再开刻",
        );
      } else {
        setFramingStatus("");
        setFailure(typeof res.data?.result === "string" && res.data.result ? `走边框未完成：${res.data.result}` : "走边框未完成");
      }
    });
  };

  const handleDiscard = async () => {
    if (!shown || busyRef.current) return undefined;
    return runExclusive(actionFlowRef, async () => {
      if (!shown || busyRef.current) return;
      const record = shown;
      busyRef.current = true;
      setBusy(true);
      setFailure("");
      let res;
      try {
        res = await postJson("/api/workflow", { action: "cancel", workflow_id: record.workflow_id });
      } finally {
        busyRef.current = false;
        setBusy(false);
      }
      if (!(res.ok && res.data?.success)) {
        setFailure(typeof res.data?.result === "string" && res.data.result ? res.data.result : "取消失败");
        return;
      }
      watchedRef.current.delete(record.workflow_id);
      forget(record.workflow_id);
    });
  };

  // 发送进度轮询（与审批卡同一套：查询失败不等于任务失败）
  const jobId = job?.id;
  const jobKind = job?.kind;
  const jobStatus = job?.status;
  useEffect(() => {
    if (!jobId || TERMINAL_STATUSES.has(jobStatus)) return undefined;
    const [id, kind] = [jobId, jobKind];
    return startJobPolling(
      (signal) => postJson("/api/workflow", { action: "status", workflow_id: id }, { signal }),
      (res) => setJob((current) => applyJobPoll(current, id, kind, res)),
    );
  }, [jobId, jobKind, jobStatus]);

  const handleEmergencyStop = useCallback(async () => {
    const current = jobRef.current;
    if (!current?.id) return;
    const id = current.id;
    const run = currentEstopRun();
    const { kind, message: text } = await trackEstop(() => stopPageTarget(sendEstopRequest, {
      jobId: id, target: estopTargetFromDescription(current.target),
    }));
    if (kind === "sent") {
      setJob((current) => markStopRequested(current, id));
      void showEstopResult(`${text || "0x18 已发送"}。0x18 不代替控制器上的硬件急停按钮，请确认设备已停止。`, { run, title: "已发送急停 0x18", tone: "warning" });
    } else {
      void showEstopResult(`${text || "急停发送失败"}。如设备仍在运动或出光，请立即按控制器上的硬件急停。`, { run, title: "急停未确认", tone: "error" });
    }
  }, []);

  const handleCancelSend = useCallback(async () => {
    const id = jobRef.current?.id;
    if (!id) return;
    const res = await postJson("/api/workflow", { action: "cancel", workflow_id: id });
    if (res.ok && res.data?.success) {
      setJob((current) => markStopRequested(current, id));
    } else {
      void showAlert(typeof res.data?.result === "string" ? res.data.result : "取消请求失败", { title: "取消未完成", tone: "error" });
    }
  }, []);

  // 顶栏急停在发送覆盖层期间也交给本窗口的任务；按 job:<id> 登记，不拦截不同设备目标的页面急停
  useEffect(
    () =>
      onEmergencyStop((detail) => {
        const current = jobRef.current;
        if (!current?.id || current.status === "completed") return false;
        if (claimEstopContext(detail, { jobId: current.id, target: estopTargetFromDescription(current.target) })) {
          void handleEmergencyStop();
        }
        return false;
      }, globalThis.window, { byTarget: true }),
    [handleEmergencyStop],
  );

  // 告诉全局悬浮小窗有几个预览被收起在后台；它只负责把本窗口重新叫出来
  const waitingCount = pending.length > 0 && hidden && !job ? pending.length : 0;
  useEffect(() => {
    if (typeof onWaitingChange === "function") onWaitingChange(waitingCount);
  }, [waitingCount, onWaitingChange]);

  useEffect(() => {
    if (reopenNonce > 0) setHidden(false);
  }, [reopenNonce]);

  // 急停后这份预览视为放弃：收到后台并清掉现场确认勾选，要开刻必须重新打开核对
  useEstopAbandon(() => {
    setChecked(false);
    setHidden(true);
  });

  const visible = enabled && Boolean(shown) && !hidden && !job;
  useModalFocusTrap({ backdropRef, dialogRef, enabled: visible, preserveInputFocus: true });
  useEffect(() => {
    if (!visible) return undefined;
    const onKey = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        if (!isTopmostModalBackdrop(backdropRef.current)) return;
        e.preventDefault();
        if (busy) return;
        setHidden(true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [visible, busy]);

  if (!enabled) return null;
  const details = shown ? workflowDetails(shown) : null;
  const notes = shown ? aiPreviewNotes(shown, { safetyWarning: resolveSoftLimitSendWarning(savedConnectionForm()) }) : [];
  const origin = shown ? originNote(shown) : "";
  const canFrame = Boolean(shown && framingRequest(shown, connection.payload));
  const externalBusy = isExternalMachineBusy(connectionStatus, Boolean(job));
  const externalReason = externalBusy ? externalMachineBusyReason(connectionStatus) : "";
  const dryRunNotice = formatDryRunConfirmNotice(dryRunStatus);
  const targetChanged = Boolean(previewTargetKey && connection.targetKey !== previewTargetKey);

  const content = visible ? (
    <div
      ref={backdropRef}
      className="mat-modal-backdrop approval-backdrop approval-center-box"
      onMouseDown={(e) => {
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget;
      }}
      onMouseUp={(e) => {
        if (e.target !== e.currentTarget) backdropPressRef.current = false;
      }}
      onClick={(e) => {
        if (backdropPressRef.current && e.target === e.currentTarget && !busy) {
          setHidden(true);
        }
        backdropPressRef.current = false;
      }}
    >
      <div ref={dialogRef} className="mat-modal approval-card" role="dialog" aria-modal="true" aria-labelledby="ai-preview-title" id="ai-preview-card">
        <div className="mat-modal-head">
          <h3 id="ai-preview-title" className="approval-title">
            <Sparkles size={18} aria-hidden="true" />
            <span>{aiOriginLabel(shown.origin)}生成了雕刻预览</span>
          </h3>
          <div className="approval-head-actions">
            <span className="approval-tag">AI 生成 · 待你确认</span>
            <button
              type="button"
              className="mat-modal-close"
              id="ai-preview-close"
              onClick={() => setHidden(true)}
              disabled={busy}
              title="稍后再看"
              aria-label="稍后再看"
            >
              <X size={16} />
            </button>
          </div>
        </div>
            <div className="mat-modal-body">
              {dryRunNotice && (
                <div className="wb-stale-notice" id="ai-preview-dry-run-notice" role="status">
                  {dryRunNotice}
                </div>
              )}
              {pending.length > 1 && <div className="approval-queue">还有 {pending.length - 1} 个 AI 预览等待处理</div>}
              <div className="approval-grid">
                <div className={`approval-preview${details?.previewInvert ? " is-invert" : ""}`} aria-label="刀路预览">
                  {previewUrl ? <img src={previewUrl} alt="刀路预览" /> : <span>{details?.previewPath ? "正在读取…" : "无预览图"}</span>}
                </div>
                <dl className="approval-kv">
                  <dt>内容</dt>
                  <dd>{details?.content || "—"}</dd>
                  <dt>材料</dt>
                  <dd>{details?.material || "—"}</dd>
                  <dt>参数</dt>
                  <dd>
                    {details?.layers?.length > 0 ? (
                      <div className="layer-summary-list is-compact" id="ai-preview-layers">
                        {details.layers.map((row) => (
                          <div
                            key={`${row.index}-${row.kind}`}
                            className={`layer-summary-row${row.isCut ? " is-cut" : ""}`}
                            data-layer-kind={row.kind}
                          >
                            <div className="layer-summary-head">
                              <span className="layer-summary-order mono">{row.index}.</span>
                              <strong className="layer-summary-name">{row.label}</strong>
                              {row.isCut ? <span className="layer-summary-cut-badge">切穿</span> : null}
                              <span className="layer-summary-craft">{row.craftLabel}</span>
                            </div>
                            <div className="layer-summary-params mono">{row.paramsText}</div>
                          </div>
                        ))}
                      </div>
                    ) : (
                      <>
                        <span className="mono">
                          {[details?.power && `功率 ${details.power}`, details?.feed, details?.passes].filter(Boolean).join(" · ") || "—"}
                        </span>
                        {typeof details?.powerPercent === "number" && (
                          <span className="approval-ruler" aria-label={`功率 ${Math.round(details.powerPercent)}%`}>
                            <i style={{ width: `${details.powerPercent}%` }} />
                          </span>
                        )}
                      </>
                    )}
                  </dd>
                  <dt>尺寸 / 时长</dt>
                  <dd>{[details?.size, details?.duration].filter(Boolean).join(" · ") || "—"}</dd>
                  <dt>目标设备</dt>
                  <dd className="ai-preview-target-dd">
                    <span id="ai-preview-target">{connection.label}</span>
                    {onOpenConnection ? (
                      <button
                        type="button"
                        className="btn btn-ghost ai-preview-conn-btn"
                        id="ai-preview-open-conn"
                        onClick={onOpenConnection}
                        disabled={busy}
                      >
                        {connection.ready ? "修改连接" : "配置设备连接"}
                      </button>
                    ) : null}
                  </dd>
                </dl>
              </div>
              {origin && (
                <div className="voice-hint ai-preview-origin wb-origin-inline" id="ai-preview-origin">
                  <OriginBadge origin={inferOriginKind(origin)} />
                  <b>{origin}</b>
                </div>
              )}
              {notes.length > 0 && <p className="approval-summary" id="ai-preview-notes">{notes.join("；")}</p>}
              {framingStatus && <p className="approval-summary" id="ai-preview-framing-status" aria-live="polite">{framingStatus}</p>}
              <p className="voice-hint" id="ai-preview-strict-hint">{strictHintText(strict)}</p>
              {!connection.ready && (
                <div className="approval-error ai-preview-missing-conn" role="alert">
                  <span>还没有配置设备地址：请先设置雕刻机 IP 或选择串口，核对后再勾选同意开刻。</span>
                  {onOpenConnection ? (
                    <button
                      type="button"
                      className="btn btn-ghost ai-preview-conn-btn"
                      id="ai-preview-alert-open-conn"
                      onClick={onOpenConnection}
                      disabled={busy}
                    >
                      配置设备连接
                    </button>
                  ) : null}
                </div>
              )}
              {targetChanged && (
                <div className="approval-error" role="alert" id="ai-preview-target-changed">
                  连接目标已切换，当前预览可能使用了旧设备的实测参数，请取消任务后重新生成预览（或切回原设备）。
                </div>
              )}
              <label className="approval-check">
                <input
                  type="checkbox"
                  id="ai-preview-site-check"
                  checked={checked}
                  disabled={busy || targetChanged}
                  onChange={(event) => setChecked(event.target.checked)}
                />
                <span>{SITE_CHECK_TEXT}</span>
              </label>
              {externalBusy && !failure && (
                <div className="approval-error" role="status" id="ai-preview-external-busy">{externalReason}</div>
              )}
              {failure && <div className="approval-error" role="alert" id="ai-preview-error">{failure}</div>}
            </div>
            <div className="mat-modal-foot">
              <button type="button" className="btn btn-ghost" id="ai-preview-later" onClick={() => setHidden(true)} disabled={busy}>
                稍后再看
              </button>
              <button
                type="button"
                className="btn btn-ghost"
                id="ai-preview-frame"
                onClick={handleFraming}
                disabled={busy || !canFrame || externalBusy}
                title={
                  externalBusy
                    ? externalReason
                    : !connection.ready
                      ? "请先配置目标设备连接"
                      : !canFrame
                        ? "当前预览没有可走的边框范围"
                        : undefined
                }
              >
                先走边框
              </button>
              <button type="button" className="btn btn-danger" id="ai-preview-discard" onClick={handleDiscard} disabled={busy}>
                取消这个任务
              </button>
              <button
                type="button"
                className="btn btn-primary"
                id="ai-preview-start"
                onClick={handleStart}
                disabled={externalBusy || !canStartAiPreview({ checked, busy, targetReady: connection.ready, targetChanged })}
                title={
                  externalBusy
                    ? externalReason
                    : targetChanged
                      ? "连接目标已切换，请取消后重新生成预览"
                      : !connection.ready
                        ? "请先配置目标设备连接"
                        : !checked
                          ? "请先勾选上方现场安全确认"
                          : undefined
                }
              >
                {busy ? "正在处理…" : externalBusy ? "激光机运行中" : "同意开刻"}
              </button>
            </div>
      </div>
    </div>
  ) : null;

  return (
    <>
      {content
        ? typeof document !== "undefined" && document.body
          ? createPortal(content, document.body)
          : content
        : null}
      <SendOverlay
        visible={Boolean(job)}
        status={job?.status}
        progress={job?.progress}
        badge="AI 任务"
        safetyNotice={jobSafetyNotice(job)}
        keepEmergencyStop={Boolean(job)}
        cancelLabel="取消后续发送"
        onCancel={handleCancelSend}
        onEmergencyStop={handleEmergencyStop}
        onClose={() => setJob(null)}
      />
    </>
  );
}
