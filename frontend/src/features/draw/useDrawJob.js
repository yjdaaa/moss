import { useEffect, useRef, useState } from "react";
import { postJson } from "../../api/client.js";
import { settleInFlight, trackInFlight } from "../../app/inFlightTargets.js";
import { showAlert, showConfirm } from "../../appDialog.js";
import {
  applyJobPoll,
  createLaunchId,
  isLaunchResultUnsure,
  jobSafetyNotice,
  launchIndeterminateMessage,
  launchNotStartedMessage,
  pollDisplayData,
  pollLaunchStatusAndVoid,
  startJobPolling,
} from "../../approvalJobMonitor.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../../approvalState.js";
import {
  buildConfirmSendPayload,
  connectedChannelMismatchReason,
  dryRunChangedDuringConfirmReason,
  extractConfirmSendWarnings,
  isDryRunEnabled,
  parseConfirmSendError,
} from "../../confirmSend.js";
import { connectionTargetKey, resolveSoftLimitSendWarning } from "../../deviceConnection.js";
import {
  drawConnectionPayload,
  drawTargetLabel,
  drawTargetMissingText,
  drawTargetReady,
  isSerial,
  safeBrowserStorage,
} from "../../drawConnection.js";
import { canResumeJob, getResumeStartLine, sendProgressFromResult } from "../../estopResumeState.js";
import { estopPressCount } from "../../estopBus.js";
import { estopTargetArgs, estopTargetFromDescription } from "../../globalEstop.js";
import {
  canSubmitConfirmSend,
  createRepeatSendState,
  freezeLaunchedDesign,
  isNestedSenderAccepted,
  onLaunchedDesign,
  registerLaunchedDesign,
  setMovedMaterialAcknowledged,
} from "../../repeatSendGuard.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { TERMINAL_STATUSES } from "../../state/statusNormalize.js";
import { runExclusive, workbenchResumeSendPrompt } from "../../workbenchParams.js";

/**
 * 创作画板发送、断点续雕、取消与轮询跟踪 Hook：
 * - 跟踪“提交时的原任务与原设备”，切换新预览或隐藏画板时不断开跟踪，供急停认领；
 * - 严格模式待审批期间只跟踪不报已开始，批准后自动接上进度，过期停止等待；
 * - 确认前后与空跑状态双重复核，HTTP 0 / 网络异常按“状态未知”按启动编号核实并尝试作废；
 * - 无法确认是否启动（`launchIndeterminate`）时记录到 `indeterminateWorkflowIds` 并强制重新勾选移动材料。
 */
export function useDrawJob({
  active = true,
  form,
  formRef,
  connectionStatus,
  connectionStatusRef,
  activeJobs = [],
  dryRunStatus = null,
  workflowId,
  workflowIdRef,
  result,
  setResult,
  previewStale,
  previewStaleRef,
  hostReady,
  summaryAllowsSend,
  setBusy,
  setStatus,
  setFramingNote,
  syncDrawStateToBackendRef,
  localSessionAcceptedRef,
  postJsonFn = postJson,
  showAlertFn = showAlert,
  showConfirmFn = showConfirm,
  startJobPollingFn = startJobPolling,
  createLaunchIdFn = createLaunchId,
}) {
  const [jobStatusUnknown, setJobStatusUnknown] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [repeatSend, setRepeatSend] = useState(() => createRepeatSendState(safeBrowserStorage()));
  const [indeterminateWorkflowIds, setIndeterminateWorkflowIds] = useState(() => new Set());
  const indeterminateWorkflowIdsRef = useRef(indeterminateWorkflowIds);
  indeterminateWorkflowIdsRef.current = indeterminateWorkflowIds;

  const dryRunStatusRef = useRef(dryRunStatus);
  dryRunStatusRef.current = dryRunStatus;
  const confirmPressRef = useRef(estopPressCount());
  const confirmDryRunRef = useRef(null);
  const resumeFlowRef = useRef(false);
  const inFlightJobsRef = useRef(new Map());

  useEffect(() => {
    const jobs = inFlightJobsRef.current;
    return () => {
      for (const job of jobs.values()) job.stop?.();
      jobs.clear();
    };
  }, []);

  // 离开画板期间机器、材料或原点都可能动过：发送确认作废，回来重新确认（已提交的发送不受影响）
  useEffect(() => {
    if (active) return;
    setConfirmOpen(false);
    setRepeatSend((current) => setMovedMaterialAcknowledged(current, false));
  }, [active]);

  /** 点开刻（或接着刻）那一刻的图案；`result` 就是用户确认的这份预览。 */
  function freezeDesign(launchId) {
    return freezeLaunchedDesign({
      launchId,
      workflowId,
      record: result?.result,
      fingerprint: repeatSend.currentFingerprint,
    });
  }

  // 任何窗口确认开刻过一份画板图案，都更新这里的重复加工记录并存回后端
  useEffect(() => onLaunchedDesign(({ fingerprint }) => {
    if (!fingerprint) return;
    setRepeatSend((current) => ({
      ...current,
      lastAcceptedFingerprint: fingerprint,
      ...(current.currentFingerprint === fingerprint ? { movedMaterialAcknowledged: false } : {}),
    }));
    localSessionAcceptedRef.current = true;
    syncDrawStateToBackendRef.current?.({ last_accepted_fingerprint: fingerprint });
  }), [localSessionAcceptedRef, syncDrawStateToBackendRef]);

  function startDrawJobPolling(
    targetWorkflowId,
    inFlight,
    { waitForApproval = false, initialStatus = "", initialUpdatedAt = 0, expiresAt = 0 } = {},
  ) {
    inFlight.stop?.();
    let awaitingApproval = Boolean(waitForApproval);
    const launchId = typeof inFlight.launchId === "string" ? inFlight.launchId : "";
    let pollState = {
      id: targetWorkflowId,
      kind: "workflow",
      status: awaitingApproval ? "pending" : "sending",
      progress: null,
      launchId,
      awaitingLaunch: Boolean(inFlight.awaitingLaunch),
      launchConfirmedStarted: !inFlight.awaitingLaunch && !awaitingApproval,
      connectionLost: Boolean(inFlight.awaitingLaunch),
    };
    const stop = startJobPollingFn(
      (signal) =>
        pollLaunchStatusAndVoid({
          launchId: awaitingApproval ? "" : launchId,
          allowVoid: Boolean(!awaitingApproval && pollState.awaitingLaunch && !pollState.launchConfirmedStarted),
          signal,
          fetchStatus: (sig) =>
            postJsonFn(
              "/api/workflow",
              {
                action: "status",
                workflow_id: targetWorkflowId,
                ...(launchId ? { launch_id: launchId } : {}),
              },
              { signal: sig },
            ),
          voidLaunch: (lid, sig) =>
            postJsonFn("/api/launches/void", { launch_id: lid, record_id: targetWorkflowId }, { signal: sig }),
        }),
      (res) => {
        if (awaitingApproval) {
          const wf = res?.ok && res?.data?.success ? res.data.result : null;
          if (!wf) {
            if (expiresAt > 0 && Date.now() / 1000 > expiresAt + 5) {
              stop();
              inFlightJobsRef.current.delete(targetWorkflowId);
              settleInFlight(targetWorkflowId);
            }
            return;
          }
          const rawStatus = wf.status || "";
          const updatedAt = Number(wf.updated_at) || 0;
          const startedNow =
            rawStatus === "sending"
            || rawStatus === "running"
            || rawStatus === "preparing"
            || (TERMINAL_STATUSES.has(rawStatus)
              && (rawStatus !== initialStatus || (initialUpdatedAt > 0 && updatedAt > initialUpdatedAt)));
          if (!startedNow) {
            if (expiresAt > 0 && Date.now() / 1000 > expiresAt + 5) {
              stop();
              inFlightJobsRef.current.delete(targetWorkflowId);
              settleInFlight(targetWorkflowId);
            }
            return;
          }
          awaitingApproval = false;
        }
        pollState = applyJobPoll(pollState, targetWorkflowId, "workflow", res);
        if (pollState.launchConfirmedStarted || pollState.launchIndeterminate) {
          registerLaunchedDesign(inFlight.design, res?.data?.result);
        }
        if (pollState.launchIndeterminate) {
          stop();
          inFlightJobsRef.current.delete(targetWorkflowId);
          settleInFlight(targetWorkflowId);
          setIndeterminateWorkflowIds((prev) => {
            const next = new Set(prev);
            next.add(targetWorkflowId);
            return next;
          });
          setRepeatSend((current) => ({ ...current, movedMaterialAcknowledged: false }));
          if (workflowIdRef.current === targetWorkflowId) {
            setJobStatusUnknown(false);
            const msg = launchIndeterminateMessage(pollState);
            setStatus(msg);
            void showAlertFn(msg, { title: "无法确认是否启动 · 请现场核实", tone: "warning" });
          }
          return;
        }
        if (pollState.launchVoidConfirmed) {
          stop();
          inFlightJobsRef.current.delete(targetWorkflowId);
          settleInFlight(targetWorkflowId);
          if (workflowIdRef.current === targetWorkflowId) {
            setJobStatusUnknown(false);
            const msg = launchNotStartedMessage(pollState);
            setStatus(msg);
            void showAlertFn(msg, {
              title: pollState.launchState === "rejected" ? "发送未启动" : "没有发出去 · 可以重试",
              tone: "warning",
            });
          }
          return;
        }
        const terminal = TERMINAL_STATUSES.has(pollState.status);
        if (terminal) {
          stop();
          inFlightJobsRef.current.delete(targetWorkflowId);
          settleInFlight(targetWorkflowId);
        }
        // 换预览只切换展示，原作业仍跟踪到终态，供隐藏画板急停。
        if (workflowIdRef.current !== targetWorkflowId) return;
        if (pollState.connectionLost) {
          setJobStatusUnknown(true);
          setStatus(jobSafetyNotice(pollState));
          return;
        }
        setJobStatusUnknown(false);
        if (res?.ok && res.data) {
          const shown = pollDisplayData(res.data, pollState);
          setResult(shown);
          const sr = shown.result?.send_result || {};
          if (pollState.progress && pollState.progress.total > 0) {
            const pct = Math.min(100, Math.round((pollState.progress.sent / pollState.progress.total) * 100));
            setStatus(
              sr.phase === "awaiting_completion"
                ? "已经发完，等机器走完最后一段…"
                : sr.mode === "sd_offline"
                  ? pct === 0
                    ? "正在把文件存到 SD 卡…"
                    : `正在从 SD 卡刻：${pct}%（${pollState.progress.sent} / ${pollState.progress.total} 行）`
                  : `正在刻：${pct}%（${pollState.progress.sent} / ${pollState.progress.total} 行）`,
            );
          }
        }
        if (terminal) {
          if (pollState.status === "completed") {
            setStatus("刻完了，机器已停下");
          } else if (pollState.status === "cancelled") {
            setStatus("任务已取消，请到设备旁确认实际停稳", { sticky: true });
          } else {
            const err =
              pollState.launchError
              || res?.data?.result?.launch?.send_result?.error
              || res?.data?.result?.send_result?.error
              || "请检查设备状态";
            setStatus(`加工未完成：${err}`, { sticky: true });
          }
        }
      },
    );
    inFlight.stop = stop;
  }

  // 严格模式审批卡批准执行、或全局活动作业表出现当前画板 workflow 时，自动接管状态轮询以便显示进度与取消任务按钮
  const startDrawJobPollingRef = useRef(null);
  startDrawJobPollingRef.current = startDrawJobPolling;
  useEffect(() => {
    const onApprovalExecuted = (event) => {
      const detail = event?.detail;
      const targetId = detail?.target_record;
      if (!targetId || targetId !== workflowIdRef.current) return;
      if (detail?.result && typeof detail.result === "object") {
        setJobStatusUnknown(false);
        setResult((prev) => ({
          success: true,
          result: {
            ...(prev?.result || {}),
            ...detail.result,
          },
        }));
      }
      setStatus("桌面审批已批准，正在同步加工进度...");
      const existing = inFlightJobsRef.current.get(targetId);
      const approvedTarget = estopTargetFromDescription(detail?.result?.send_result?.target);
      const inFlight = existing || {
        jobId: targetId,
        target: approvedTarget,
        design: freezeLaunchedDesign({ workflowId: targetId, record: detail?.result }),
      };
      inFlightJobsRef.current.set(targetId, inFlight);
      trackInFlight(targetId, inFlight.target);
      startDrawJobPollingRef.current?.(targetId, inFlight);
    };
    window.addEventListener("moss:approval-executed", onApprovalExecuted);
    return () => window.removeEventListener("moss:approval-executed", onApprovalExecuted);
  }, [setResult, setStatus, workflowIdRef]);

  useEffect(() => {
    if (!workflowId || !Array.isArray(activeJobs) || activeJobs.length === 0) return;
    const matched = activeJobs.find(
      (job) => (job?.workflowId || job?.workflow_id || job?.jobId || job?.job_id) === workflowId,
    );
    if (!matched || inFlightJobsRef.current.has(workflowId)) return;
    const inFlight = { jobId: workflowId, target: estopTargetFromDescription(matched.target), design: freezeLaunchedDesign({ workflowId }) };
    inFlightJobsRef.current.set(workflowId, inFlight);
    trackInFlight(workflowId, inFlight.target);
    startDrawJobPollingRef.current?.(workflowId, inFlight);
  }, [workflowId, activeJobs]);

  function blockIfDrawDeviceUnavailable(title) {
    const liveForm = formRef.current;
    const liveStatus = connectionStatusRef.current;
    const mismatchMsg = connectedChannelMismatchReason(liveStatus, liveForm);
    if (mismatchMsg) {
      setStatus(mismatchMsg);
      void showAlertFn(mismatchMsg, { title, tone: "warning" });
      return true;
    }
    if (isExternalMachineBusy(liveStatus, inFlightJobsRef.current.size > 0)) {
      const reason = externalMachineBusyReason(liveStatus);
      setStatus(reason);
      void showAlertFn(reason, { title: "激光机正在运行", tone: "warning" });
      return true;
    }
    return false;
  }

  function openSendConfirmation() {
    if (!workflowId) return;
    if (previewStale) {
      setStatus("画布或参数已改动，请先重新生成预览后再发送");
      void showAlertFn("画布图形或参数已改动，当前预览仍是上一版旧图；请先点击「重新生成预览」。", {
        title: "预览已过期",
        tone: "warning",
      });
      return;
    }
    if (!hostReady) {
      setStatus(drawTargetMissingText(form));
      return;
    }
    if (!summaryAllowsSend) {
      setStatus("当前预览不可发送：材料参数未验证或服务端未提供 confirm_send");
      return;
    }
    if (blockIfDrawDeviceUnavailable("发送失败 · 所选通道未连接")) return;
    if (!canSubmitConfirmSend(repeatSend) || (indeterminateWorkflowIdsRef.current.has(workflowId) && !repeatSend.movedMaterialAcknowledged)) {
      setStatus("相同图案或上次状态未确认时再次发送前，请勾选“我已经换了料，或挪了位置”");
    }
    confirmPressRef.current = estopPressCount();
    confirmDryRunRef.current = isDryRunEnabled(dryRunStatusRef.current);
    setConfirmOpen(true);
  }

  async function confirmSend(offlineSd = false) {
    if (confirmPressRef.current !== estopPressCount()) return;
    const form = formRef.current;
    if (!workflowId || !drawTargetReady(form)) {
      setStatus(workflowId ? drawTargetMissingText(form) : "请先生成预览");
      return;
    }
    if (previewStale) {
      setConfirmOpen(false);
      setStatus("画布或参数已改动，请先重新生成预览后再发送");
      return;
    }
    if (!summaryAllowsSend) {
      setStatus("当前预览不可发送：材料参数未验证或服务端未提供 confirm_send");
      return;
    }
    if (!canSubmitConfirmSend(repeatSend) || (indeterminateWorkflowIdsRef.current.has(workflowId) && !repeatSend.movedMaterialAcknowledged)) {
      setStatus("相同图案或上次状态未确认时再次发送前，请勾选“我已经换了料，或挪了位置”");
      return;
    }
    const dryRunAtConfirm = confirmDryRunRef.current ?? isDryRunEnabled(dryRunStatusRef.current);
    const dryRunMismatch = dryRunChangedDuringConfirmReason(dryRunAtConfirm, dryRunStatusRef.current);
    if (dryRunMismatch) {
      setConfirmOpen(false);
      setStatus(dryRunMismatch);
      void showAlertFn(dryRunMismatch, { title: "空跑状态已变化 · 拦截发送", tone: "warning" });
      return;
    }
    if (inFlightJobsRef.current.has(workflowId)) return;
    if (blockIfDrawDeviceUnavailable("发送失败 · 所选通道未连接")) {
      setConfirmOpen(false);
      return;
    }
    setFramingNote("");
    setBusy(true);
    setStatus(offlineSd ? "正在存到 SD 卡…" : "正在发送…");
    const launchId = createLaunchIdFn();
    const inFlight = { jobId: workflowId, target: estopTargetArgs(form) };
    inFlight.launchId = launchId;
    inFlight.awaitingLaunch = false;
    inFlight.design = freezeDesign(launchId);
    inFlightJobsRef.current.set(workflowId, inFlight);
    trackInFlight(workflowId, inFlight.target);
    try {
      const res = await postJsonFn(
        "/api/workflow",
        buildConfirmSendPayload(workflowId, drawConnectionPayload(form), {
          launch_id: launchId,
          offline_sd: Boolean(offlineSd) && !isSerial(form),
          run_in_background: true,
          wait_for_response: true,
          ...(dryRunAtConfirm ? { require_dry_run: true } : {}),
        }),
      );
      const data = res.data || { success: false, result: `HTTP ${res.status}` };
      setConfirmOpen(false);
      if (isApprovalRequiredResponse(res)) {
        setStatus(approvalPendingMessage(res, "发送任务"), { sticky: true });
        startDrawJobPolling(workflowId, inFlight, {
          waitForApproval: true,
          initialStatus: result?.result?.status || "",
          initialUpdatedAt: Number(result?.result?.updated_at) || 0,
          expiresAt: Number(data?.result?.expires_at) || 0,
        });
      } else if (isLaunchResultUnsure(res)) {
        inFlight.awaitingLaunch = true;
        setJobStatusUnknown(true);
        setStatus("状态未知：发送结果未知，正在按启动编号核实。取消任务与顶栏急停仍可使用。");
        startDrawJobPolling(workflowId, inFlight);
      } else {
        setJobStatusUnknown(false);
        const sendError = parseConfirmSendError({ status: res.status, data }, "发送被拒绝");
        const isMachineMismatch = sendError.kind === "preview_machine_mismatch";
        if (!isMachineMismatch) {
          setResult(data);
        }
        const safeData = res.ok ? data : { ...data, success: false };
        if (isNestedSenderAccepted(safeData)) registerLaunchedDesign(inFlight.design, safeData.result);
        if (res.ok && data.success) {
          setIndeterminateWorkflowIds((prev) => {
            if (!prev.has(workflowId)) return prev;
            const next = new Set(prev);
            next.delete(workflowId);
            return next;
          });
          const resolvedTarget = estopTargetFromDescription(data.result?.send_result?.target);
          if (resolvedTarget) {
            inFlight.target = resolvedTarget;
            trackInFlight(workflowId, resolvedTarget);
          }
          const sendWarnings = extractConfirmSendWarnings(data);
          const baseMsg = data.result?.speech || (offlineSd ? "已开始从 SD 卡刻" : "已开始刻");
          setStatus(sendWarnings.length > 0 ? `${baseMsg}；⚠️ ${sendWarnings.join("；")}` : baseMsg);
          startDrawJobPolling(workflowId, inFlight);
        } else {
          setStatus(sendError.message, { sticky: true });
          if (isMachineMismatch) {
            void showAlertFn(sendError.message, { title: sendError.title, tone: "warning" });
          }
        }
      }
    } catch (error) {
      inFlight.awaitingLaunch = true;
      setJobStatusUnknown(true);
      setStatus(`状态未知：发送请求异常（${error.message || error}），正在按启动编号核实；必要时请点取消任务或顶栏急停。`);
      startDrawJobPolling(workflowId, inFlight);
    } finally {
      if (!inFlight.stop) {
        inFlightJobsRef.current.delete(workflowId);
        settleInFlight(workflowId);
      }
      setBusy(false);
    }
  }

  async function resumeWorkflow() {
    if (inFlightJobsRef.current.has(workflowId)) return undefined;
    return runExclusive(resumeFlowRef, async () => {
      if (!workflowId || !hostReady) {
        setStatus(workflowId ? drawTargetMissingText(form) : "请先生成预览");
        return;
      }
      if (previewStale) {
        setStatus("画布或参数已改动，当前中断任务已过期，请先重新生成预览");
        void showAlertFn("画布或参数已修改，禁止在旧刀路上直接断点续雕！请先点击「重新生成预览」。", {
          title: "预览已过期 · 拦截续雕",
          tone: "warning",
        });
        return;
      }
      const sendProgress = sendProgressFromResult(result?.result?.send_result);
      if (!canResumeJob(sendProgress, result?.result?.status, dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined)) return;
      if (inFlightJobsRef.current.has(workflowId)) return;
      if (blockIfDrawDeviceUnavailable("断点续雕失败 · 所选通道未连接")) return;
      const expectedTargetKey = connectionTargetKey(formRef.current);
      const dryRunAtConfirm = isDryRunEnabled(dryRunStatusRef.current);

      const startLine = getResumeStartLine(sendProgress);
      const safetyWarning = resolveSoftLimitSendWarning(form, undefined, connectionStatus);
      const resumePrompt = workbenchResumeSendPrompt({
        workflow: result?.result,
        material: form.material,
        thickness: form.thickness_mm,
        targetLabel: drawTargetLabel(form),
        startLine,
        totalLines: sendProgress.total,
        safetyWarning,
        sendWarnings: sendProgress?.warnings,
        dryRunStatus,
        forceRepeat: indeterminateWorkflowIdsRef.current.has(workflowId),
      });
      const press = estopPressCount();
      const confirmed = await showConfirmFn(resumePrompt.message, {
        title: resumePrompt.title,
        tone: "warning",
        danger: resumePrompt.danger,
        requireCheck: resumePrompt.requireCheck,
        confirmText: resumePrompt.confirmText,
        cancelText: "取消",
      });
      if (!confirmed || press !== estopPressCount()) {
        setStatus("已取消断点续雕确认，机器未启动");
        return;
      }
      const resumeDryRunMismatch = dryRunChangedDuringConfirmReason(dryRunAtConfirm, dryRunStatusRef.current);
      if (resumeDryRunMismatch) {
        setStatus(resumeDryRunMismatch);
        void showAlertFn(resumeDryRunMismatch, { title: "空跑状态已变化 · 拦截续雕", tone: "warning" });
        return;
      }
      if (previewStaleRef.current || workflowIdRef.current !== workflowId) {
        setStatus("确认期间画布或参数已变更，已拦截断点续雕，请先重新生成预览");
        return;
      }
      if (inFlightJobsRef.current.has(workflowId)) return;
      if (blockIfDrawDeviceUnavailable("断点续雕失败 · 所选通道未连接")) return;
      const liveForm = formRef.current;
      if (connectionTargetKey(liveForm) !== expectedTargetKey || !drawTargetReady(liveForm)) {
        const msg = "确认期间目标设备已变更，已拦截断点续雕，请核对设备后再试";
        setStatus(msg);
        void showAlertFn(msg, { title: "目标设备已变更 · 拦截续雕", tone: "warning" });
        return;
      }

      setFramingNote("");
      setBusy(true);
      setStatus(`正在从第 ${startLine} 行发起断点续雕...`);
      const launchId = createLaunchIdFn();
      const inFlight = { jobId: workflowId, target: estopTargetArgs(liveForm) };
      inFlight.launchId = launchId;
      inFlight.awaitingLaunch = false;
      inFlight.design = freezeDesign(launchId);
      inFlightJobsRef.current.set(workflowId, inFlight);
      trackInFlight(workflowId, inFlight.target);
      try {
        const res = await postJsonFn("/api/workflow", {
          action: "resume",
          workflow_id: workflowId,
          confirmed: true,
          launch_id: launchId,
          ...(dryRunAtConfirm ? { require_dry_run: true } : {}),
          ...drawConnectionPayload(liveForm),
          run_in_background: true,
          wait_for_response: true,
        });
        const data = res.data || { success: false, result: `HTTP ${res.status}` };
        if (isApprovalRequiredResponse(res)) {
          setStatus(approvalPendingMessage(res, "断点续雕"), { sticky: true });
          startDrawJobPolling(workflowId, inFlight, {
            waitForApproval: true,
            initialStatus: result?.result?.status || "",
            initialUpdatedAt: Number(result?.result?.updated_at) || 0,
            expiresAt: Number(data?.result?.expires_at) || 0,
          });
          return;
        }
        if (isLaunchResultUnsure(res)) {
          inFlight.awaitingLaunch = true;
          setJobStatusUnknown(true);
          setStatus("状态未知：断点续雕请求结果未知，正在按启动编号核实，请勿重复续雕；必要时请点取消任务或顶栏急停。");
          startDrawJobPolling(workflowId, inFlight);
          return;
        }
        setJobStatusUnknown(false);
        setResult(data);
        if (res.ok && data.success) {
          setIndeterminateWorkflowIds((prev) => {
            if (!prev.has(workflowId)) return prev;
            const next = new Set(prev);
            next.delete(workflowId);
            return next;
          });
          const resolvedTarget = estopTargetFromDescription(data.result?.send_result?.target);
          if (resolvedTarget) {
            inFlight.target = resolvedTarget;
            trackInFlight(workflowId, resolvedTarget);
          }
          const sendWarnings = Array.isArray(data.result?.send_result?.warnings)
            ? data.result.send_result.warnings.filter((w) => typeof w === "string" && w.trim())
            : [];
          const baseMsg = data.result?.speech || `断点续雕已启动：正在从第 ${startLine} 行继续执行...`;
          setStatus(sendWarnings.length > 0 ? `${baseMsg}；⚠️ ${sendWarnings.join("；")}` : baseMsg);
          startDrawJobPolling(workflowId, inFlight);
        } else {
          setStatus((typeof data.result === "string" && data.result) || "断点恢复失败", { sticky: true });
        }
      } catch (error) {
        inFlight.awaitingLaunch = true;
        setJobStatusUnknown(true);
        setStatus(`状态未知：断点续雕请求异常（${error.message || error}），正在按启动编号核实；必要时请点取消任务或顶栏急停。`);
        startDrawJobPolling(workflowId, inFlight);
      } finally {
        if (!inFlight.stop) {
          inFlightJobsRef.current.delete(workflowId);
          settleInFlight(workflowId);
        }
        setBusy(false);
      }
    });
  }

  async function cancelWorkflow() {
    if (!workflowId) return;
    const confirmed = await showConfirmFn(
      "确认取消当前画板任务吗？若设备正在雕刻，将停止后续发送并请求安全停机（紧急情况请直接按顶栏红色「急停 0x18」或机器实体急停）。",
      {
        title: "确认取消任务",
        tone: "warning",
        confirmText: "取消任务",
        cancelText: "保留",
      },
    );
    if (!confirmed) return;
    setFramingNote("");
    setBusy(true);
    setStatus("提交取消...");
    try {
      const res = await postJsonFn("/api/workflow", { action: "cancel", workflow_id: workflowId });
      const data = res.data || { success: false, result: `HTTP ${res.status}` };
      if (res.ok && data.success) {
        setJobStatusUnknown(false);
        setResult(data);
      }
      setStatus(
        res.ok && data.success
          ? data.result?.speech || "已更新"
          : (typeof data.result === "string" && data.result) || "操作失败",
      );
    } catch (error) {
      setStatus(`请求失败：${error.message || error}`);
    } finally {
      setBusy(false);
    }
  }

  return {
    inFlightJobsRef,
    jobStatusUnknown,
    setJobStatusUnknown,
    confirmOpen,
    setConfirmOpen,
    repeatSend,
    setRepeatSend,
    indeterminateWorkflowIds,
    blockIfDrawDeviceUnavailable,
    openSendConfirmation,
    confirmSend,
    resumeWorkflow,
    cancelWorkflow,
  };
}
