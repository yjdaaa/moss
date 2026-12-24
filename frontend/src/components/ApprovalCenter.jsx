import React, { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { HOME_APPROVALS, requestVoiceFocus } from "../voiceFocus.js";
import { ShieldAlert, X } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, JOB_WAKEUP_EVENT, fetchPreviewBlobUrl, getJson, postJson } from "../api/client.js";
import { hasDesktopSession } from "../authSession.js";
import { showAlert, showEstopResult } from "../appDialog.js";
import { isTopmostModalBackdrop } from "./AppDialog.jsx";
import { useModalFocusTrap } from "./useModalFocusTrap.js";
import { currentEstopRun, onEmergencyStop } from "../estopBus.js";
import { claimEstopContext, estopTargetFromDescription, stopPageTarget } from "../globalEstop.js";
import { sendEstopRequest, trackEstop, useEstopAbandon } from "../usePageEstop.js";
import { extractWorkflowInfo, TERMINAL_STATUSES } from "../state/statusNormalize.js";
import {
  APPROVAL_POLL_MS,
  agentApprovalPreview,
  approvalCheckText,
  approvalTagText,
  approvedInPrivateWindow,
  approvalErrorText,
  canApprove,
  clockOffsetSeconds,
  kindLabel,
  newPendingIds,
  orderPending,
  rejectApprovalRequest,
  resolveApprovalWarnings,
  secondsLeft,
  shortDigest,
  sourceLabel,
  targetText,
  workflowDetails,
} from "../approvalState.js";
import { createSigGatedPoller } from "../pollGuard.js";
import { resolveSoftLimitSendWarning } from "../deviceConnection.js";
import { formatDryRunConfirmNotice } from "../laserBenchPrompt.js";
import { SendOverlay } from "./SendOverlay.jsx";
import { voiceApi } from "../voiceApi.js";
import { applyJobPoll, markStopRequested, jobSafetyNotice, startJobPolling } from "../approvalJobMonitor.js";

const SOURCE_SHORT = { mcp_bridge: "小智", lan: "局域网设备", gateway: "小智", voice: "小智" };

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
 * 全局审批卡（技术书 §9.5.2，实施清单 P1-09）：挂在 App 根组件，任何页面都会弹出。
 * 只在桌面端（有桌面会话）工作；浏览器与 Android 不轮询、不显示。
 * 批准后加工任务进入发送覆盖层（STAGE_MAP 四步不变），全程可“取消后续发送”与“急停 0x18”。
 */
export function ApprovalCenter({
  open,
  onOpenChange,
  onPendingCountChange,
  onPendingTargetsChange = null,
  pendingApprovalSig = null,
  dryRunStatus = null,
}) {
  const [pending, setPending] = useState([]);
  const [offset, setOffset] = useState(0);
  const [ttl, setTtl] = useState(120);
  const [shown, setShown] = useState(null);
  const [checked, setChecked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState(null);
  const [details, setDetails] = useState(null);
  const [previewUrl, setPreviewUrl] = useState("");
  const [, setTick] = useState(0);
  const [job, setJob] = useState(null);
  const seenRef = useRef(new Set());
  const dismissedRef = useRef(new Set());
  const targetsSigRef = useRef(null);
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const backdropPressRef = useRef(false);
  const jobRef = useRef(null);
  jobRef.current = job;
  const sigRef = useRef(pendingApprovalSig);
  sigRef.current = pendingApprovalSig;
  const pendingLenRef = useRef(0);
  pendingLenRef.current = pending.length;
  const pollerRef = useRef(null);
  const enabled = hasDesktopSession();

  // 同步待审批列表：空闲且后端摘要未变时跳过空转请求；后端查询出错返回 null 时照常每轮拉取；有新请求到达时随 system/info 立即唤醒弹出
  useEffect(() => {
    if (!enabled) return undefined;
    const handle = startApprovalCenterPolling({
      initialSig: sigRef.current,
      isIdle: () => pendingLenRef.current === 0 && !jobRef.current,
      applyResult: (result) => {
        const rawApprovals = Array.isArray(result.approvals) ? result.approvals : [];
        if (typeof onPendingTargetsChange === "function") {
          const targets = rawApprovals.map((item) => item?.target_record).filter(Boolean);
          const nextSig = targets.join("\n");
          if (nextSig !== targetsSigRef.current) {
            targetsSigRef.current = nextSig;
            onPendingTargetsChange(targets);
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
        onPendingCountChange?.(list.length);
        const fresh = newPendingIds(seenRef.current, list);
        list.forEach((item) => seenRef.current.add(item.approval_id));
        if (fresh.length > 0 && !jobRef.current) onOpenChange?.(true);
      },
    });
    pollerRef.current = handle.poller;
    return () => {
      pollerRef.current = null;
      handle.stop();
    };
  }, [enabled, onOpenChange, onPendingCountChange, onPendingTargetsChange]);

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
    if (!next && open) onOpenChange?.(false);
  }, [pending, shown, failure, busy, open, onOpenChange]);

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
        const res = await postJson("/api/workflow", { action: "status", workflow_id: shownTarget });
        if (cancelled || !(res.ok && res.data?.success)) return;
        const info = workflowDetails(res.data.result);
        setDetails(info);
        if (info.previewPath) {
          blobUrl = await fetchPreviewBlobUrl(info.previewPath);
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
      onPendingCountChange?.(next.length);
      if (typeof onPendingTargetsChange === "function") {
        const targets = next.map((item) => item?.target_record).filter(Boolean);
        targetsSigRef.current = targets.join("\n");
        onPendingTargetsChange(targets);
      }
      return next;
    });
  }, [onPendingCountChange, onPendingTargetsChange]);

  useEffect(() => {
    if (!shown || failure || busy || remaining > 0) return;
    removeShown(shown.approval_id);
  }, [remaining, shown, failure, busy, removeShown]);

  const approvingRef = useRef("");
  const handleApprove = async () => {
    if (!shown || !canApprove({ checked, busy, failed: Boolean(failure), remaining })) return;
    const approval = shown;
    setBusy(true);
    approvingRef.current = approval.target_record;
    const res = await postJson(`/v1/approvals/${encodeURIComponent(approval.approval_id)}/approve`, {
      digest: approval.digest,
    });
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
    onOpenChange?.(false);
    const result = res.data.result?.result;
    const sendWarnings = result?.send_result?.warnings;
    if (approval.kind === "workflow_confirm_send") {
      const info = extractWorkflowInfo(result);
      setJob({
        kind: "workflow",
        id: approval.target_record,
        status: info.status || "sending",
        progress: null,
        target: result?.send_result?.target,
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
      setJob({
        kind: "calibration",
        id: approval.target_record,
        status: "sending",
        progress: null,
        target: result?.send_result?.target,
        ...(Array.isArray(sendWarnings) && sendWarnings.length > 0 ? { warnings: sendWarnings } : {}),
      });
    } else {
      const message = typeof result === "string" ? result : approval.summary;
      void showAlert(message || "已执行", { title: `已批准：${kindLabel(approval.kind)}`, tone: "success" });
    }
  };

  const handleReject = async () => {
    if (!shown || busy) return;
    const approval = shown;
    setBusy(true);
    const outcome = await rejectApprovalRequest(approval, {
      cancelHomeApproval: voiceApi.homeApprovalCancel,
      postReject: postJson,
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
  };

  // 查询失败不等于任务失败；轮询互不重叠，旧请求不能覆盖新任务。
  const jobId = job?.id;
  const jobKind = job?.kind;
  const jobStatus = job?.status;
  useEffect(() => {
    if (!jobId || TERMINAL_STATUSES.has(jobStatus)) return undefined;
    const [id, kind] = [jobId, jobKind];
    return startJobPolling(
      (signal) => kind === "calibration"
        ? postJson("/api/material-lab/status", { calibration_id: id }, { signal })
        : postJson("/api/workflow", { action: "status", workflow_id: id }, { signal }),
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
      void showEstopResult(`${text || "0x18 已发送"}。0x18 不代替控制器上的硬件急停按钮，请确认设备已停止。`, {
        run,
        title: "已发送急停 0x18",
        tone: "warning",
      });
    } else {
      void showEstopResult(`${text || "急停发送失败"}。如设备仍在运动或出光，请立即按控制器上的硬件急停。`, {
        run,
        title: "急停未确认",
        tone: "error",
      });
    }
  }, []);

  const handleCancel = useCallback(async () => {
    if (!job) return;
    if (job.kind !== "workflow") {
      await handleEmergencyStop();
      return;
    }
    const res = await postJson("/api/workflow", { action: "cancel", workflow_id: job.id });
    if (res.ok && res.data?.success) {
      setJob((current) => markStopRequested(current, job.id));
    } else {
      void showAlert(typeof res.data?.result === "string" ? res.data.result : "取消请求失败", { title: "取消未完成", tone: "error" });
    }
  }, [job, handleEmergencyStop]);

  // 顶栏急停在审批执行期间也有效（发送覆盖层盖住顶栏时用覆盖层里的按钮）；按 job:<id> 登记，不拦截不同设备目标的页面急停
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

  // 急停后这张卡视为放弃：收起并清掉现场确认勾选，请求仍留在顶栏“审批”里，要继续必须重新核对
  useEstopAbandon(() => {
    // 批准已提交、还在等刀路落盘：审批卡拿不到设备地址，页面急停的目标也可能是另一台，按任务编号让后端作废它（还没开始启动、查不到编号时对所有设备生效）
    if (approvingRef.current) {
      void sendEstopRequest("/api/safe-action", { action: "emergency_stop", confirmed: true, job_id: approvingRef.current });
    }
    setChecked(false);
    onOpenChange?.(false);
  });

  const approvalOpen = enabled && Boolean(open && shown);
  useModalFocusTrap({ backdropRef, dialogRef, enabled: approvalOpen, preserveInputFocus: true });
  const dismissApproval = useCallback(() => {
    if (busy || !shown) return;
    if (failure) {
      removeShown(shown.approval_id);
    } else {
      onOpenChange?.(false);
    }
  }, [busy, shown, failure, removeShown, onOpenChange]);

  useEffect(() => {
    if (!approvalOpen) return undefined;
    const onKey = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        if (!isTopmostModalBackdrop(backdropRef.current)) return;
        e.preventDefault();
        dismissApproval();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [approvalOpen, dismissApproval]);

  if (!enabled) return null;

  const percent = shown && ttl > 0 ? Math.max(0, Math.min(100, (remaining / ttl) * 100)) : 0;
  const isWorkflow = shown?.kind === "workflow_confirm_send";
  const approvalWarnings = resolveApprovalWarnings(shown, details, resolveSoftLimitSendWarning);
  const privateOnly = approvedInPrivateWindow(shown?.kind);
  const dryRunNotice = !privateOnly && shown?.kind !== "agent_run" ? formatDryRunConfirmNotice(dryRunStatus) : "";
  // n67：独立安全窗口已取消，改为跳到语音中心“隐私与家居 → 家居 → 家居审批”
  const openPrivateApproval = () => {
    requestVoiceFocus(HOME_APPROVALS);
    if (window.location.pathname !== "/voice") {
      window.history.pushState({}, "", "/voice");
      window.dispatchEvent(new PopStateEvent("popstate"));
    }
    onOpenChange?.(false);
  };

  const content = approvalOpen ? (
    <div
      ref={backdropRef}
      className="mat-modal-backdrop approval-backdrop approval-center-box approval-center-modal"
      onMouseDown={(e) => {
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget;
      }}
      onMouseUp={(e) => {
        if (e.target !== e.currentTarget) backdropPressRef.current = false;
      }}
      onClick={(e) => {
        if (backdropPressRef.current && e.target === e.currentTarget && !busy) {
          dismissApproval();
        }
        backdropPressRef.current = false;
      }}
    >
      <div ref={dialogRef} className="mat-modal approval-card" role="dialog" aria-modal="true" aria-labelledby="approval-title" id="approval-card">
        <div className="mat-modal-head">
          <h3 id="approval-title" className="approval-title">
            <ShieldAlert size={18} aria-hidden="true" />
            <span>{SOURCE_SHORT[shown.source] || "远程"}请求{kindLabel(shown.kind)}</span>
          </h3>
          <div className="approval-head-actions">
            <span className="approval-tag">{approvalTagText(shown.kind)}</span>
            <button
              type="button"
              className="mat-modal-close"
              id="approval-dismiss"
              onClick={dismissApproval}
              disabled={busy}
              title={failure ? "关闭" : "稍后处理"}
              aria-label={failure ? "关闭" : "稍后处理"}
            >
              <X size={16} />
            </button>
          </div>
        </div>
            <div className="mat-modal-body">
              {dryRunNotice && (
                <div className="wb-stale-notice" id="approval-dry-run-notice" role="status">
                  {dryRunNotice}
                </div>
              )}
              {pending.length > 1 && (
                <div className="approval-queue">还有 {pending.length - 1} 个请求等待处理</div>
              )}
              <div className="approval-grid">
                <div className={`approval-preview${details?.previewInvert ? " is-invert" : ""}`} aria-label="刀路预览">
                  {previewUrl ? (
                    <img src={previewUrl} alt="刀路预览" />
                  ) : (
                    <span>{isWorkflow ? (details ? "无预览图" : "正在读取…") : kindLabel(shown.kind)}</span>
                  )}
                </div>
                <dl className="approval-kv">
                  <dt>内容</dt>
                  <dd>{details?.content || shown.summary}</dd>
                  {isWorkflow && (
                    <>
                      <dt>材料</dt>
                      <dd>{details?.material || "—"}</dd>
                      <dt>参数</dt>
                      <dd>
                        {details?.layers?.length > 0 ? (
                          <div className="layer-summary-list is-compact" id="approval-layers">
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
                    </>
                  )}
                  <dt>目标设备</dt>
                  <dd>{targetText(shown.target)}</dd>
                  <dt>来源</dt>
                  <dd>{sourceLabel(shown.source, shown.session_id)}</dd>
                  <dt>摘要</dt>
                  <dd className="mono" title={shown.digest}>sha256 {shortDigest(shown.digest)}</dd>
                </dl>
              </div>
              {shown.kind === "external_tool" && <div className="voice-hint"><b>参数预览（敏感字段已隐藏，长内容可能截断）</b><pre className="approval-center-code">{JSON.stringify(shown.external?.arguments ?? {}, null, 2)}</pre><span>这是第三方操作，不代表 MOSS 验证过该服务的安全性。不确定时请选择拒绝。</span></div>}
              {shown.kind === "agent_run" && shown.agent && (() => {
                const agentPreview = agentApprovalPreview(shown.agent);
                return agentPreview ? (
                  <div className="voice-hint" id="approval-agent-preview">
                    <b>{`Agent 任务预览 · ${agentPreview.providerLabel} · 工作目录：${agentPreview.workspaceLabel}`}</b>
                    <pre className="approval-center-code">{agentPreview.task}</pre>
                    <span>{agentPreview.warning}</span>
                  </div>
                ) : null;
              })()}
              {shown.summary && details?.content && details.content !== shown.summary ? (
                <p className="approval-summary">{shown.summary}</p>
              ) : null}
              {approvalWarnings.length > 0 && (
                <div className="voice-hint" id="approval-risk-warnings" role="note">
                  {`⚠️ 风险提示：${approvalWarnings.join("；")}`}
                </div>
              )}
              {!failure && (
                <div className="approval-timer" aria-live="polite">
                  <span className="mono">{remaining} s</span>
                  <div className="approval-bar"><i style={{ width: `${percent}%` }} /></div>
                  <span>过期后需重新发起</span>
                </div>
              )}
              {privateOnly ? (
                <div className="voice-hint" id="approval-private-hint">家居控制要在“语音中心 → 隐私与家居 → 家居审批”里核对参数后批准；批准后会实际操作设备。不确定时请拒绝。</div>
              ) : (
              <label className="approval-check">
                <input
                  type="checkbox"
                  id="approval-site-check"
                  checked={checked}
                  disabled={Boolean(failure) || busy}
                  onChange={(event) => setChecked(event.target.checked)}
                />
                <span>{approvalCheckText(shown.kind)}</span>
              </label>
              )}
              {failure && (
                <div className="approval-error" role="alert" id="approval-error">{failure.text}</div>
              )}
            </div>
            <div className="mat-modal-foot">
              {failure ? (
                <button type="button" className="btn btn-ghost" id="approval-close" onClick={() => removeShown(shown.approval_id)}>
                  关闭
                </button>
              ) : (
                <>
                  <button type="button" className="btn btn-ghost" id="approval-later" onClick={() => onOpenChange?.(false)} disabled={busy}>
                    稍后处理
                  </button>
                  <button type="button" className="btn btn-danger" id="approval-reject" onClick={handleReject} disabled={busy}>
                    拒绝
                  </button>
                  {privateOnly ? (
                    <button type="button" className="btn btn-primary" id="approval-open-private" onClick={openPrivateApproval} disabled={busy}>
                      去家居审批
                    </button>
                  ) : (
                  <button
                    type="button"
                    className="btn btn-primary"
                    id="approval-approve"
                    onClick={handleApprove}
                    disabled={!canApprove({ checked, busy, failed: Boolean(failure), remaining })}
                    title={
                      remaining <= 0
                        ? "该审批请求已过期"
                        : !checked
                          ? "请先勾选上方现场安全确认"
                          : undefined
                    }
                  >
                    {busy ? "正在处理…" : shown.kind === "external_tool" ? "批准本次调用" : "批准并开始"}
                  </button>
                  )}
                </>
              )}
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
        badge="桌面审批"
        safetyNotice={jobSafetyNotice(job)}
        keepEmergencyStop={Boolean(job)}
        cancelLabel={job?.kind === "workflow" ? "取消后续发送" : "停止"}
        onCancel={handleCancel}
        onEmergencyStop={handleEmergencyStop}
        onClose={() => setJob(null)}
      />
    </>
  );
}
