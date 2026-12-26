import { useCallback, useEffect, useRef, useState } from "react";
import { DEFAULT_READ_TIMEOUT_MS, JOB_WAKEUP_EVENT, fetchPreviewBlobUrl, getJson, postJson } from "../api/client.js";
import { showAlert } from "../appDialog.js";
import { hasDesktopSession } from "../authSession.js";
import { isDryRunEnabled } from "../confirmSend.js";
import { resolveSoftLimitSendWarning } from "../deviceConnection.js";
import { formatDryRunConfirmNotice } from "../laserBenchPrompt.js";
import { createSigGatedPoller } from "../pollGuard.js";
import { extractWorkflowInfo } from "../state/statusNormalize.js";
import { freezeLaunchedDesign } from "../repeatSendGuard.js";
import { sendEstopRequest, useEstopAbandon } from "../usePageEstop.js";
import { voiceApi } from "../voiceApi.js";
import {
  APPROVAL_POLL_MS,
  approvedInPrivateWindow,
  approvalErrorText,
  canApprove,
  clockOffsetSeconds,
  isLaserApprovalKind,
  kindLabel,
  newPendingIds,
  orderPending,
  rejectApprovalRequest,
  resolveApprovalWarnings,
  secondsLeft,
  workflowDetails,
} from "../approvalState.js";

/**
 * 启动全局审批卡轮询控制器（导出供单测验证 sig 为 null / 空闲未变 / 变化立即唤醒三类行为）。
 */
export function startApprovalCenterPolling({
  initialSig = null,
  isIdle,
  applyResult,
  getJsonFn = getJson,
  setIntervalFn = setInterval,
  clearIntervalFn = clearInterval,
  doc = typeof document !== "undefined" ? document : null,
}) {
  let cancelled = false;
  const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
  const poller = createSigGatedPoller({
    initialSig,
    isIdle,
    fetchAndApply: async (isCurrent) => {
      const res = await getJsonFn("/v1/approvals?status=pending", {
        signal: controller?.signal,
        timeoutMs: DEFAULT_READ_TIMEOUT_MS,
      });
      if (cancelled || !isCurrent() || !(res.ok && res.data?.success)) return false;
      applyResult(res.data.result || {});
      return true;
    },
  });
  void poller.sync();
  const timer = setIntervalFn(() => {
    if (doc?.hidden) return;
    void poller.tickInterval();
  }, APPROVAL_POLL_MS);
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
 * 全局审批队列管理（【安全】，shell.md 3.9 & 4.2）。
 * 只在桌面端（有桌面会话）工作；浏览器与 Android 不轮询、不显示。
 */
export function useApprovalQueue({
  open = false,
  onOpenChange = null,
  onPendingCountChange = null,
  onPendingTargetsChange = null,
  pendingApprovalSig = null,
  dryRunStatus = null,
  hasActiveJobRef = null,
  onStartJob = null,
  enabledOverride = undefined,
  getJsonFn = getJson,
  postJsonFn = postJson,
  fetchPreviewFn = fetchPreviewBlobUrl,
  showAlertFn = showAlert,
  sendEstopFn = sendEstopRequest,
  cancelHomeApprovalFn = voiceApi.homeApprovalCancel,
} = {}) {
  const [pending, setPending] = useState([]);
  const [offset, setOffset] = useState(0);
  const [ttl, setTtl] = useState(120);
  const [shown, setShown] = useState(null);
  const [checked, setCheckedState] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState(null);
  const [details, setDetails] = useState(null);
  const [previewUrl, setPreviewUrl] = useState("");
  const [, setTick] = useState(0);

  const dryRunEnabled = isDryRunEnabled(dryRunStatus);
  const dryRunEnabledRef = useRef(dryRunEnabled);
  dryRunEnabledRef.current = dryRunEnabled;
  const prevDryRunRef = useRef(dryRunEnabled);
  const checkedDryRunRef = useRef(null);

  const setChecked = useCallback((next) => {
    const value = Boolean(next);
    checkedDryRunRef.current = value ? dryRunEnabledRef.current : null;
    setCheckedState(value);
  }, []);

  const seenRef = useRef(new Set());
  const dismissedRef = useRef(new Set());
  const targetsSigRef = useRef(null);
  const approvingRef = useRef("");
  const sigRef = useRef(pendingApprovalSig);
  sigRef.current = pendingApprovalSig;
  const pendingLenRef = useRef(0);
  pendingLenRef.current = pending.length;
  const pollerRef = useRef(null);

  const callbacksRef = useRef(null);
  callbacksRef.current = {
    onOpenChange, onPendingCountChange, onPendingTargetsChange, onStartJob,
    hasActiveJobRef, getJsonFn, postJsonFn, fetchPreviewFn, showAlertFn, sendEstopFn, cancelHomeApprovalFn,
  };

  const enabled = enabledOverride !== undefined ? Boolean(enabledOverride) : hasDesktopSession();

  // 同步待审批列表：空闲且后端摘要未变时跳过空转请求；后端查询出错返回 null 时照常每轮拉取；有新请求到达时随 system/info 立即唤醒弹出
  useEffect(() => {
    if (!enabled) return undefined;
    const handle = startApprovalCenterPolling({
      initialSig: sigRef.current,
      isIdle: () => pendingLenRef.current === 0 && !callbacksRef.current.hasActiveJobRef?.current,
      getJsonFn: (...args) => callbacksRef.current.getJsonFn(...args),
      applyResult: (result) => {
        const rawApprovals = Array.isArray(result.approvals) ? result.approvals : [];
        if (typeof callbacksRef.current.onPendingTargetsChange === "function") {
          const targets = rawApprovals.map((item) => item?.target_record).filter(Boolean);
          const nextSig = targets.join("\n");
          if (nextSig !== targetsSigRef.current) {
            targetsSigRef.current = nextSig;
            callbacksRef.current.onPendingTargetsChange(targets);
          }
        }
        const list = orderPending(rawApprovals).filter((item) => !dismissedRef.current.has(item.approval_id));
        const nextOffset = clockOffsetSeconds(result.server_time);
        setOffset((prev) => (Math.abs(nextOffset - prev) >= 1 ? nextOffset : prev));
        if (typeof result.ttl_seconds === "number") setTtl(result.ttl_seconds);
        setPending((previous) => {
          if (list.length === 0 && previous.length === 0) return previous;
          if (
            list.length === previous.length &&
            list.every((item, idx) => item.approval_id === previous[idx]?.approval_id && item.status === previous[idx]?.status)
          ) {
            return previous;
          }
          return list;
        });
        callbacksRef.current.onPendingCountChange?.(list.length);
        const fresh = newPendingIds(seenRef.current, list);
        list.forEach((item) => seenRef.current.add(item.approval_id));
        if (fresh.length > 0 && !callbacksRef.current.hasActiveJobRef?.current) {
          callbacksRef.current.onOpenChange?.(true);
        }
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
    void pollerRef.current?.updateSig(pendingApprovalSig);
  }, [enabled, pendingApprovalSig]);

  // 选择当前显示的请求：批准/拒绝在途期间（busy）或失败原因显示期间锁定当前卡片，防止 240ms 轮询提前冲掉 shown
  useEffect(() => {
    if (busy) return;
    if (failure) {
      if (!shown) setFailure(null);
      else return;
    }
    if (shown && pending.some((item) => item.approval_id === shown.approval_id)) return;
    const next = pending[0] || null;
    setShown(next);
    setChecked(false);
    if (!next && open) callbacksRef.current.onOpenChange?.(false);
  }, [pending, shown, failure, busy, open, setChecked]);

  // A4：空跑状态变化时立即清掉已勾选的现场确认，防止卡片原写“空跑不出光”却在关掉空跑后直接批准真出光
  useEffect(() => {
    if (prevDryRunRef.current === dryRunEnabled) return;
    prevDryRunRef.current = dryRunEnabled;
    if (shown && isLaserApprovalKind(shown.kind)) {
      setChecked(false);
    }
  }, [dryRunEnabled, shown, setChecked]);

  // 加工内容详情与刀路预览：换一张审批才重新加载（同一审批的类型与目标不会变）
  const shownApprovalId = shown?.approval_id;
  const shownKind = shown?.kind;
  const shownTarget = shown?.target_record;
  useEffect(() => {
    let cancelled = false;
    let blobUrl = "";
    setDetails(null);
    setPreviewUrl("");
    if (shownApprovalId && shownKind === "workflow_confirm_send") {
      (async () => {
        const res = await callbacksRef.current.postJsonFn("/api/workflow", {
          action: "status",
          workflow_id: shownTarget,
        });
        if (cancelled || !(res.ok && res.data?.success)) return;
        const info = workflowDetails(res.data.result);
        setDetails(info);
        if (info.previewPath) {
          blobUrl = await callbacksRef.current.fetchPreviewFn(info.previewPath);
          if (cancelled) {
            if (blobUrl) URL.revokeObjectURL(blobUrl);
            return;
          }
          setPreviewUrl(blobUrl);
        }
      })();
    }
    return () => {
      cancelled = true;
      if (blobUrl) URL.revokeObjectURL(blobUrl);
    };
  }, [shownApprovalId, shownKind, shownTarget]);

  // 倒计时：每秒刷新；归零时自动关闭卡片（服务端同时把请求记为过期）
  const remaining = shown ? secondsLeft(shown.expires_at, offset) : 0;
  useEffect(() => {
    if (!open || !shown || failure) return undefined;
    const timer = setInterval(() => setTick((value) => value + 1), 1000);
    return () => clearInterval(timer);
  }, [open, shown, failure]);

  const removeShown = useCallback((approvalId) => {
    dismissedRef.current.add(approvalId);
    setFailure(null);
    setShown(null);
    setPending((list) => {
      const next = list.filter((item) => item.approval_id !== approvalId);
      callbacksRef.current.onPendingCountChange?.(next.length);
      if (typeof callbacksRef.current.onPendingTargetsChange === "function") {
        const targets = next.map((item) => item?.target_record).filter(Boolean);
        targetsSigRef.current = targets.join("\n");
        callbacksRef.current.onPendingTargetsChange(targets);
      }
      return next;
    });
  }, []);

  useEffect(() => {
    if (!shown || failure || busy || remaining > 0) return;
    removeShown(shown.approval_id);
  }, [remaining, shown, failure, busy, removeShown]);

  const approve = useCallback(async () => {
    if (!shown || !canApprove({ checked, busy, failed: Boolean(failure), remaining })) return;
    const approval = shown;
    const isLaser = isLaserApprovalKind(approval.kind);
    const expectedDryRun = checkedDryRunRef.current ?? dryRunEnabledRef.current;
    if (isLaser && checkedDryRunRef.current !== null && checkedDryRunRef.current !== dryRunEnabledRef.current) {
      setChecked(false);
      return;
    }
    setBusy(true);
    approvingRef.current = approval.target_record;
    const res = await callbacksRef.current.postJsonFn(
      `/v1/approvals/${encodeURIComponent(approval.approval_id)}/approve`,
      {
        digest: approval.digest,
        ...(isLaser ? { expected_dry_run: Boolean(expectedDryRun) } : {}),
      },
    );
    approvingRef.current = "";
    setBusy(false);
    if (!(res.ok && res.data?.success)) {
      const code = res.data?.detail?.error_code || null;
      const fallback = typeof res.data?.result === "string" ? res.data.result : "";
      setFailure({ code, text: approvalErrorText(code, fallback, approval.kind) });
      return;
    }
    removeShown(approval.approval_id);
    try {
      window.dispatchEvent(
        new CustomEvent(JOB_WAKEUP_EVENT, {
          detail: { reason: "approval_action", action: "approve", kind: approval.kind, source: "approval-center" },
        }),
      );
    } catch {
      // 非浏览器环境忽略
    }
    callbacksRef.current.onOpenChange?.(false);
    const result = res.data.result?.result;
    const sendWarnings = result?.send_result?.warnings;
    if (approval.kind === "workflow_confirm_send") {
      const info = extractWorkflowInfo(result);
      callbacksRef.current.onStartJob?.({
        kind: "workflow",
        id: approval.target_record,
        status: info.status || "sending",
        progress: null,
        target: result?.send_result?.target,
        launchConfirmedStarted: true,
        design: freezeLaunchedDesign({ workflowId: approval.target_record, record: result }),
        ...(Array.isArray(sendWarnings) && sendWarnings.length > 0 ? { warnings: sendWarnings } : {}),
      });
      try {
        window.dispatchEvent(
          new CustomEvent("moss:approval-executed", {
            detail: { kind: approval.kind, target_record: approval.target_record, result },
          }),
        );
      } catch {
        // 非浏览器环境忽略事件广播
      }
    } else if (approval.kind === "calibration_send") {
      callbacksRef.current.onStartJob?.({
        kind: "calibration",
        id: approval.target_record,
        status: "sending",
        progress: null,
        target: result?.send_result?.target,
        ...(Array.isArray(sendWarnings) && sendWarnings.length > 0 ? { warnings: sendWarnings } : {}),
      });
    } else {
      const message = typeof result === "string" ? result : approval.summary;
      void callbacksRef.current.showAlertFn(message || "已执行", {
        title: `已批准：${kindLabel(approval.kind)}`,
        tone: "success",
      });
    }
  }, [shown, checked, busy, failure, remaining, removeShown, setChecked]);

  const reject = useCallback(async () => {
    if (!shown || busy) return;
    const approval = shown;
    setBusy(true);
    const outcome = await rejectApprovalRequest(approval, {
      cancelHomeApproval: callbacksRef.current.cancelHomeApprovalFn,
      postReject: callbacksRef.current.postJsonFn,
    });
    setBusy(false);
    if (!outcome.ok) {
      setFailure({ code: outcome.code, text: approvalErrorText(outcome.code, outcome.fallback, approval.kind) });
      return;
    }
    removeShown(approval.approval_id);
    try {
      window.dispatchEvent(
        new CustomEvent(JOB_WAKEUP_EVENT, {
          detail: { reason: "approval_action", action: "reject", kind: approval.kind, source: "approval-center" },
        }),
      );
    } catch {
      // 非浏览器环境忽略
    }
  }, [shown, busy, removeShown]);

  // 急停后这张卡视为放弃：收起并清掉现场确认勾选，请求仍留在顶栏“审批”里，要继续必须重新核对
  useEstopAbandon(() => {
    // E5：批准已提交、还在等刀路落盘：按任务编号让后端作废它（还没开始启动、查不到编号时对所有设备生效）
    if (approvingRef.current) {
      void callbacksRef.current.sendEstopFn("/api/safe-action", {
        action: "emergency_stop",
        confirmed: true,
        job_id: approvingRef.current,
      });
    }
    setChecked(false);
    callbacksRef.current.onOpenChange?.(false);
  });

  const later = useCallback(() => {
    if (busy) return;
    callbacksRef.current.onOpenChange?.(false);
  }, [busy]);

  const dismiss = useCallback(() => {
    if (busy || !shown) return;
    if (failure) {
      removeShown(shown.approval_id);
    } else {
      callbacksRef.current.onOpenChange?.(false);
    }
  }, [busy, shown, failure, removeShown]);

  const percent = shown && ttl > 0 ? Math.max(0, Math.min(100, (remaining / ttl) * 100)) : 0;
  const warnings = resolveApprovalWarnings(shown, details, resolveSoftLimitSendWarning);
  const privateOnly = approvedInPrivateWindow(shown?.kind);
  const dryRunNotice = !privateOnly && shown?.kind !== "agent_run" ? formatDryRunConfirmNotice(dryRunStatus) : "";

  return {
    enabled, pending, shown, details, previewUrl, remaining, ttl, percent,
    checked, setChecked, busy, failure, warnings, privateOnly, dryRunNotice,
    approve, reject, later, dismiss, removeShown,
  };
}
