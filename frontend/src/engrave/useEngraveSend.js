import { useCallback, useEffect, useRef, useState } from "react";
import { postJson } from "../api/client.js";
import { settleInFlight, trackInFlight } from "../app/inFlightTargets.js";
import { getCurrentDialog, resolveDialog, showAlert, showConfirm } from "../appDialog.js";
import {
  applyJobPoll,
  createLaunchId,
  GENERATION_UNAVAILABLE,
  isLaunchResultUnsure,
  jobSafetyNotice,
  launchIndeterminateMessage,
  launchNotStartedMessage,
  pollLaunchStatusAndVoid,
  startJobPolling,
  watchApprovedLaunch,
} from "../approvalJobMonitor.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../approvalState.js";
import {
  buildConfirmSendPayload,
  connectedChannelMismatchReason,
  dryRunChangedDuringConfirmReason,
  isDryRunEnabled,
  parseConfirmSendError,
} from "../confirmSend.js";
import { connectionTargetKey, resolveSoftLimitSendWarning } from "../deviceConnection.js";
import { drawTargetLabel, drawTargetReady } from "../drawConnection.js";
import { estopPressCount } from "../estopBus.js";
import { canResumeJob, getDryRunResumeBlockedMessage, getResumeStartLine, sendProgressFromResult } from "../estopResumeState.js";
import { estopTargetArgs, estopTargetFromDescription } from "../globalEstop.js";
import {
  LAST_SENT_SHA_KEY,
  freezeLaunchedDesign,
  isRepeatDesign,
  isUncertainDesign,
  loadLastAcceptedFingerprint,
  onLaunchedDesign,
  registerLaunchedDesign,
} from "../repeatSendGuard.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import { TERMINAL_STATUSES } from "../state/statusNormalize.js";
import {
  readControllerOverride,
  recordControllerOverride,
  runExclusive,
  sendProgressForUnknownResult,
  workbenchCanonicalTarget,
  workbenchConfirmSendPrompt,
  workbenchConnectionFields,
  workbenchResumeSendPrompt,
} from "../workbenchParams.js";
import { buildMakeConfirmDialogOptions, buildMakeResumeDialogOptions } from "./makeConfirmPrompt.js";

const ACTIVE_OVERLAY_STATUSES = new Set(["preparing", "running", "sending", "awaiting_completion"]);

function isActiveOverlayStatus(status) {
  return ACTIVE_OVERLAY_STATUSES.has(status);
}

/**
 * 检查外壳 `activeJobs` 中是否存在除当前雕刻会话在跑任务之外的其他活动/状态未知任务
 * （如语音发起、试刻、画板或重开软件前遗留的任务）。无阻塞任务返回空串。
 */
export function otherActiveJobBusyReason(activeJobs, { activeWorkflowId = "", isJobActive = false } = {}) {
  if (!Array.isArray(activeJobs) || activeJobs.length === 0) return "";
  const activeId = String(activeWorkflowId || "").trim();
  const others = activeJobs.filter((job) => {
    if (!job) return false;
    if (isJobActive && activeId) {
      const wfId = String(job.workflowId || job.workflow_id || "").trim();
      const jobId = String(job.jobId || job.job_id || "").trim();
      if (wfId === activeId || jobId === activeId) return false;
    }
    return true;
  });
  if (others.length === 0) return "";
  if (others.some((job) => job.stateUnknown)) {
    return "有待确认停机的任务，机器可能仍在运行；请先到设备旁确认并解除提醒后再开始雕刻";
  }
  if (others.some((job) => job.framing)) {
    return "当前正在走边框，请等走边框结束后再开始雕刻";
  }
  return "当前已有其他任务正在运行（如语音、试刻或重启前发起的任务），请等它完成后再开始雕刻";
}

function readInitialLastSentSha() {
  try {
    const legacy = globalThis.localStorage?.getItem(LAST_SENT_SHA_KEY) || "";
    if (legacy) return legacy;
    return loadLastAcceptedFingerprint(globalThis.localStorage) || "";
  } catch {
    return "";
  }
}

/**
 * 雕刻发送、断点续雕、取消与轮询跟踪 Hook（可挂在外壳层）：
 * - 自己持有正在跑 / 待续刻的任务编号 `activeWorkflowId`，与用户正在编辑的下一件草稿解耦；
 *   正在刻 A 时准备下一件 B 的预览绝不停掉 A 的轮询或丢掉 A 的急停目标，取消 / 续刻均精准指向所属任务；
 *   A 跑完前新草稿 B 不能开刻；
 * - 只有请求正在发出（`isPreparing`）时禁止收起弹层；`running` 与“结果未知”都允许收起弹层并继续跟踪；
 * - 确认前、确认后、自动连接后各复查一次：预览未过期且未在更新、workflow_id 未变、通道与目标未变、
 *   无外部占用、未按急停；确认框开着时预览变了立即自动作废；
 * - 请求无回音（`status === 0` 或抛异常）按“结果未知”处理：绝不报失败、绝不放开重发，保留停止和急停。
 */
export function useEngraveSend({
  workflowRef,
  setWorkflow = null,
  previewStaleRef,
  previewBusyRef = null,
  currentWorkflowId = "",
  currentSignature = "",
  previewStale = false,
  dimensions = null,
  timeEstimate = null,
  material = "",
  thickness = "",
  surfaceOnlyMaterial = false,
  gcodeLineCount = 0,
  connectionFormRef,
  deviceConnectionRef,
  connectionStatusRef,
  controllerOverride = null,
  onControllerOverrideChange = null,
  activeJobs = [],
  dryRunStatus = null,
  offlineSd = false,
  verifyConnectionBeforeSend = null,
  confirmStyle = "legacy",
  onSendAccepted = null,
  onLog = null,
  postJsonFn = postJson,
  showConfirmFn = showConfirm,
  showAlertFn = showAlert,
  trackInFlightFn = trackInFlight,
  settleInFlightFn = settleInFlight,
  startJobPollingFn = startJobPolling,
} = {}) {
  const [overlayStatus, setOverlayStatus] = useState("pending");
  const [sendProgress, setSendProgress] = useState(null);
  const [pollSafetyNotice, setPollSafetyNotice] = useState("");
  const [activeWorkflowId, setActiveWorkflowId] = useState("");
  const [lastSentSha256, setLastSentSha256] = useState(readInitialLastSentSha);

  const overlayStatusRef = useRef(overlayStatus);
  const sendProgressRef = useRef(sendProgress);
  const activeWorkflowIdRef = useRef(activeWorkflowId);
  const activeWorkflowRef = useRef(null);
  const sendInFlightRef = useRef(false);
  const confirmSendFlowRef = useRef(false);
  const resumeSendFlowRef = useRef(false);
  const pollingCleanupRef = useRef(null);
  const lastLoggedPctRef = useRef(-1);
  const activeConfirmRef = useRef(null);
  const indeterminateWorkflowIdsRef = useRef(new Set());

  const postJsonRef = useRef(postJsonFn);
  const showConfirmRef = useRef(showConfirmFn);
  const showAlertRef = useRef(showAlertFn);
  const trackInFlightRef = useRef(trackInFlightFn);
  const settleInFlightRef = useRef(settleInFlightFn);
  const startJobPollingRef = useRef(startJobPollingFn);

  // 最新值经 ref 读取，避免确认等待 / 自动握手异步窗口读到旧闭包
  const latestRef = useRef({});
  latestRef.current = {
    dimensions,
    timeEstimate,
    material,
    thickness,
    surfaceOnlyMaterial,
    gcodeLineCount,
    controllerOverride,
    onControllerOverrideChange,
    activeJobs,
    dryRunStatus,
    offlineSd,
    verifyConnectionBeforeSend,
    confirmStyle,
    onSendAccepted,
    onLog,
    lastSentSha256,
    currentSignature,
  };
  overlayStatusRef.current = overlayStatus;
  sendProgressRef.current = sendProgress;
  activeWorkflowIdRef.current = activeWorkflowId;
  postJsonRef.current = postJsonFn;
  showConfirmRef.current = showConfirmFn;
  showAlertRef.current = showAlertFn;
  trackInFlightRef.current = trackInFlightFn;
  settleInFlightRef.current = settleInFlightFn;
  startJobPollingRef.current = startJobPollingFn;

  useEffect(() => () => pollingCleanupRef.current?.(), []);

  // 确认框开着时若预览或输入变了，立刻作废并关闭确认框
  useEffect(() => {
    const active = activeConfirmRef.current;
    if (!active) return;
    if (
      previewStale
      || (active.workflowId && currentWorkflowId !== active.workflowId)
      || (active.signature && currentSignature !== active.signature)
    ) {
      active.invalidated = true;
      const currentDlg = getCurrentDialog();
      if (currentDlg && currentDlg.id === active.dialogId) {
        resolveDialog(currentDlg.id, false);
      }
    }
  }, [currentWorkflowId, currentSignature, previewStale]);

  const stopPolling = useCallback(() => {
    pollingCleanupRef.current?.();
    pollingCleanupRef.current = null;
  }, []);

  /**
   * 新预览落地时清理已结束任务的旧状态；
   * 【安全】若当前有任务在途（preparing / running / sending / awaiting_completion，含结果未知），
   * 绝不停掉它的轮询、绝不清空 activeWorkflowId 与 inFlightTargets！
   */
  const resetRunState = useCallback(() => {
    if (isActiveOverlayStatus(overlayStatusRef.current)) {
      return;
    }
    pollingCleanupRef.current?.();
    pollingCleanupRef.current = null;
    overlayStatusRef.current = "pending";
    activeWorkflowIdRef.current = "";
    activeWorkflowRef.current = null;
    setOverlayStatus("pending");
    setActiveWorkflowId("");
    setSendProgress(null);
    setPollSafetyNotice("");
  }, []);

  const abandonedByEstop = useCallback((pressCount, action) => {
    if (estopPressCount() === pressCount) return false;
    latestRef.current.onLog?.("GATE", `已按急停，${action}已放弃`, "warn");
    return true;
  }, []);

  const blockIfConnectedElsewhere = useCallback(
    (title, action = "发送") => {
      const msg = connectedChannelMismatchReason(connectionStatusRef?.current, connectionFormRef?.current);
      if (!msg) return false;
      latestRef.current.onLog?.("GATE", `${action}被安全门禁拦截：${msg}`, "warn");
      void showAlertRef.current(msg, { title, tone: "warning" });
      return true;
    },
    [connectionFormRef, connectionStatusRef],
  );

  // 请求转成等待桌面审批后本页不再跟踪进度，但审批真正开刻时仍要登记这份图案
  const watchApproval = useCallback((design, res) => {
    watchApprovedLaunch({
      design,
      expiresAt: Number(res?.data?.result?.expires_at) || 0,
      postJsonFn: postJsonRef.current,
      startPollingFn: startJobPollingRef.current,
    });
  }, []);
  useEffect(() => onLaunchedDesign(({ gcodeSha }) => { if (gcodeSha) setLastSentSha256(gcodeSha); }), []);

  // 查询失败保留最后已知任务状态，绝不撤掉停止与急停控制；
  // 携带 launchId 时严格以后端登记与原子作废为准：只有后端确认已作废/未启动才解锁，绝不靠计时猜测（r142）
  const startStatusPolling = useCallback(
    (
      workflowId,
      initialProgress = sendProgressRef.current,
      { launchId = "", awaitingLaunch = false, resumeFallback = null, design = null } = {},
    ) => {
      pollingCleanupRef.current?.();
      let state = {
        id: workflowId,
        kind: "workflow",
        status: "sending",
        progress: initialProgress,
        launchId: launchId || "",
        awaitingLaunch: Boolean(awaitingLaunch),
        launchConfirmedStarted: !awaitingLaunch,
        connectionLost: Boolean(awaitingLaunch),
      };
      const stop = startJobPollingRef.current(
        (signal) =>
          pollLaunchStatusAndVoid({
            launchId: state.launchId,
            allowVoid: Boolean(state.awaitingLaunch && !state.launchConfirmedStarted),
            signal,
            fetchStatus: (sig) =>
              postJsonRef.current(
                "/api/workflow",
                {
                  action: "status",
                  workflow_id: workflowId,
                  ...(state.launchId ? { launch_id: state.launchId } : {}),
                },
                { signal: sig },
              ),
            voidLaunch: (lid, sig) =>
              postJsonRef.current(
                "/api/launches/void",
                { launch_id: lid, record_id: workflowId },
                { signal: sig },
              ),
          }),
        (res) => {
          state = applyJobPoll(state, workflowId, "workflow", res);
          if (state.launchConfirmedStarted || state.launchIndeterminate) {
            registerLaunchedDesign(design, res?.data?.result);
          }
          if (state.launchIndeterminate) {
            stop();
            settleInFlightRef.current(workflowId);
            if (pollingCleanupRef.current === stop) pollingCleanupRef.current = null;
            indeterminateWorkflowIdsRef.current.add(workflowId);
            if (resumeFallback) {
              overlayStatusRef.current = resumeFallback.status || "cancelled";
              activeWorkflowIdRef.current = workflowId;
              activeWorkflowRef.current = resumeFallback.workflow || activeWorkflowRef.current;
              sendProgressRef.current = resumeFallback.progress ?? null;
              setOverlayStatus(overlayStatusRef.current);
              setActiveWorkflowId(workflowId);
              setSendProgress(resumeFallback.progress ?? null);
            } else {
              overlayStatusRef.current = "pending";
              activeWorkflowIdRef.current = "";
              activeWorkflowRef.current = null;
              sendProgressRef.current = null;
              setOverlayStatus("pending");
              setActiveWorkflowId("");
              setSendProgress(null);
            }
            const msg = launchIndeterminateMessage(state);
            setPollSafetyNotice(msg);
            latestRef.current.onLog?.("DISPATCH", msg, "warn");
            void showAlertRef.current(msg, { title: "无法确认是否启动 · 请现场核实", tone: "warning" });
            return;
          }
          if (state.launchVoidConfirmed) {
            stop();
            settleInFlightRef.current(workflowId);
            if (pollingCleanupRef.current === stop) pollingCleanupRef.current = null;
            if (resumeFallback) {
              overlayStatusRef.current = resumeFallback.status || "cancelled";
              activeWorkflowIdRef.current = workflowId;
              activeWorkflowRef.current = resumeFallback.workflow || activeWorkflowRef.current;
              sendProgressRef.current = resumeFallback.progress ?? null;
              setOverlayStatus(overlayStatusRef.current);
              setActiveWorkflowId(workflowId);
              setSendProgress(resumeFallback.progress ?? null);
            } else {
              overlayStatusRef.current = "pending";
              activeWorkflowIdRef.current = "";
              activeWorkflowRef.current = null;
              sendProgressRef.current = null;
              setOverlayStatus("pending");
              setActiveWorkflowId("");
              setSendProgress(null);
            }
            const msg = launchNotStartedMessage(state);
            const title = state.launchState === "rejected" ? "发送未启动" : "没有发出去 · 可以重试";
            setPollSafetyNotice(msg);
            latestRef.current.onLog?.("DISPATCH", msg, "warn");
            void showAlertRef.current(msg, { title, tone: "warning" });
            return;
          }
          if (state.connectionLost) {
            setPollSafetyNotice(jobSafetyNotice(state));
            if (state.pollFailures === 1) {
              latestRef.current.onLog?.("POLL", "设备状态暂时未知，继续查询；不把通信异常当作停机", "warn");
            }
            return;
          }
          setPollSafetyNotice((notice) => (notice.startsWith("状态未知") ? "" : notice));
          const sr = (res?.data?.result?.launch ? res.data.result.launch.send_result : res?.data?.result?.send_result) || {};
          if (sr.last_status_report) {
            const target = sr.target || state.progress?.target || connectionFormRef?.current;
            recordControllerOverride(target, sr.last_status_report);
            latestRef.current.onControllerOverrideChange?.(readControllerOverride(connectionFormRef?.current));
          }
          const fromSr = sendProgressFromResult(sr);
          if (fromSr && fromSr.total > 0) {
            setSendProgress((prev) => ({
              ...fromSr,
              ...(!fromSr.warnings?.length && prev?.warnings?.length ? { warnings: prev.warnings } : {}),
              ...(!fromSr.last_status_report && prev?.last_status_report
                ? { last_status_report: prev.last_status_report }
                : {}),
            }));
            const pct = Math.min(100, Math.round((fromSr.sent / fromSr.total) * 100));
            if (pct > 0 && pct % 25 === 0 && pct !== lastLoggedPctRef.current) {
              lastLoggedPctRef.current = pct;
              latestRef.current.onLog?.("STREAM", `进度同步: ${pct}% (${fromSr.sent} 行)`, "info");
            }
          } else if (state.progress) {
            setSendProgress((prev) => ({
              ...state.progress,
              target: sr.target || prev?.target || "",
              phase: sr.phase,
              ...(sr.last_status_report || prev?.last_status_report
                ? { last_status_report: sr.last_status_report || prev?.last_status_report }
                : {}),
            }));
            const pct = Math.min(100, Math.round((state.progress.sent / state.progress.total) * 100));
            if (pct > 0 && pct % 25 === 0 && pct !== lastLoggedPctRef.current) {
              lastLoggedPctRef.current = pct;
              latestRef.current.onLog?.("STREAM", `进度同步: ${pct}% (${state.progress.sent} 行)`, "info");
            }
          }
          overlayStatusRef.current = state.status;
          setOverlayStatus(state.status);
          if (TERMINAL_STATUSES.has(state.status)) {
            stop();
            settleInFlightRef.current(workflowId);
            if (pollingCleanupRef.current === stop) pollingCleanupRef.current = null;
            if (state.status === "completed") {
              latestRef.current.onLog?.(
                "SUCCESS",
                `[成功] ${sr.total_lines || state.progress?.total || 0} 行已确认，控制器完成状态已核验`,
                "ok",
              );
            } else {
              latestRef.current.onLog?.(
                "TERMINAL",
                `任务记录为 ${state.status}：${sr.error || "请到设备旁确认实际状态"}`,
                "warn",
              );
            }
          }
        },
      );
      pollingCleanupRef.current = stop;
    },
    [connectionFormRef],
  );

  const confirmSendFlow = useCallback(async () => {
    // 正在刻上一件（或上一件结果未知）期间，新草稿可以继续编辑预览，但绝不能开刻
    if (isActiveOverlayStatus(overlayStatusRef.current)) {
      const msg = "上一件任务仍在雕刻（或结果未知待确认），请等它完成或停稳后再开始下一件。";
      latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${msg}`, "warn");
      void showAlertRef.current(msg, { title: "激光机正在运行", tone: "warning" });
      return false;
    }
    const otherJobReasonBeforeConfirm = otherActiveJobBusyReason(latestRef.current.activeJobs, {
      activeWorkflowId: activeWorkflowIdRef.current,
      isJobActive: false,
    });
    if (otherJobReasonBeforeConfirm) {
      latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${otherJobReasonBeforeConfirm}`, "warn");
      void showAlertRef.current(otherJobReasonBeforeConfirm, { title: "激光机正在运行", tone: "warning" });
      return false;
    }

    const currentWorkflow = workflowRef?.current;
    if (!currentWorkflow?.workflow_id) {
      void showAlertRef.current("请先计算加工轨迹，预览并确认加工参数后方可发送", { title: "尚未生成预览", tone: "warning" });
      return false;
    }
    if (previewBusyRef?.current || previewStaleRef?.current) {
      void showAlertRef.current(
        "内容、材料或参数已修改，当前预览仍在更新或仍是上一轮旧刀路！请等待新预览落地后再开始雕刻。",
        { title: "预览已过期 · 已拦截旧刀路", tone: "warning" },
      );
      return false;
    }

    const pressCount = estopPressCount();
    const expectedWorkflowId = currentWorkflow.workflow_id;
    let workflowForPrompt = currentWorkflow;
    if (
      currentWorkflow?.artifacts?.gcode_materializing
      && !(currentWorkflow.confirmation_snapshot?.gcode_sha256 || currentWorkflow.artifacts?.gcode_sha256)
    ) {
      try {
        for (let attempt = 0; attempt < 20; attempt += 1) {
          const statusRes = await postJsonRef.current("/api/workflow", {
            action: "status",
            workflow_id: expectedWorkflowId,
          });
          if (
            previewBusyRef?.current
            || previewStaleRef?.current
            || workflowRef?.current?.workflow_id !== expectedWorkflowId
          ) {
            latestRef.current.onLog?.("GATE", "等待刀路准备期间参数或预览已变更，已拦截旧刀路发送", "warn");
            void showAlertRef.current("等待刀路准备期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
              title: "预览已过期 · 已拦截旧刀路",
              tone: "warning",
            });
            return false;
          }
          if (statusRes?.ok && statusRes.data?.success && statusRes.data.result?.workflow_id === expectedWorkflowId) {
            workflowForPrompt = statusRes.data.result;
            setWorkflow?.(workflowForPrompt);
            const readySha =
              workflowForPrompt.confirmation_snapshot?.gcode_sha256 || workflowForPrompt.artifacts?.gcode_sha256;
            if (!workflowForPrompt.artifacts?.gcode_materializing || readySha) {
              break;
            }
          } else {
            break;
          }
          await new Promise((resolve) => setTimeout(resolve, 50));
          if (
            previewBusyRef?.current
            || previewStaleRef?.current
            || workflowRef?.current?.workflow_id !== expectedWorkflowId
          ) {
            latestRef.current.onLog?.("GATE", "等待刀路准备期间参数或预览已变更，已拦截旧刀路发送", "warn");
            void showAlertRef.current("等待刀路准备期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
              title: "预览已过期 · 已拦截旧刀路",
              tone: "warning",
            });
            return false;
          }
        }
      } catch {
        // 状态刷新失败不阻断，后续 confirm_send 仍由后端阻塞等待落盘并复核物理 SHA-256
      }
      if (
        previewBusyRef?.current
        || previewStaleRef?.current
        || workflowRef?.current?.workflow_id !== expectedWorkflowId
      ) {
        latestRef.current.onLog?.("GATE", "确认前参数或预览已变更，已拦截旧刀路发送", "warn");
        void showAlertRef.current("确认前内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
          title: "预览已过期 · 已拦截旧刀路",
          tone: "warning",
        });
        return false;
      }
    }

    if (abandonedByEstop(pressCount, "本次发送")) return false;
    if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) return false;
    if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef?.current);
      latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${reason}`, "warn");
      void showAlertRef.current(reason, { title: "发送失败 · 激光机正在运行", tone: "warning", confirmText: "知道了" });
      return false;
    }

    // 确认框显示的目标、软限位提示与确认后复核用的目标取自同一时刻最新值
    const liveForm = connectionFormRef?.current;
    const expectedTargetKey = connectionTargetKey(liveForm);
    const targetName = drawTargetReady(liveForm) ? drawTargetLabel(liveForm) : "";
    const safetyWarning = resolveSoftLimitSendWarning(liveForm, undefined, connectionStatusRef?.current);
    const resolvedTargetLabel =
      targetName
      || (liveForm?.connection_mode === "serial"
        ? liveForm.port || "未选串口"
        : `${liveForm?.network_host || "未填 IP"}:${liveForm?.network_telnet_port}`);
    const snap = latestRef.current;
    const dryRunAtConfirm = isDryRunEnabled(snap.dryRunStatus);
    const useOfflineSd = Boolean(snap.offlineSd && liveForm?.connection_mode === "network");

    const design = freezeLaunchedDesign({ workflowId: expectedWorkflowId, record: workflowForPrompt });
    const needsRepeat = () => indeterminateWorkflowIdsRef.current.has(expectedWorkflowId) || isRepeatDesign(design, latestRef.current.lastSentSha256);
    const forceRepeat = needsRepeat();
    const prompt =
      snap.confirmStyle === "sheet"
        ? buildMakeConfirmDialogOptions({
            workflow: workflowForPrompt,
            material: snap.material,
            thickness: snap.thickness,
            surfaceOnly: snap.surfaceOnlyMaterial,
            targetLabel: resolvedTargetLabel,
            dimensions: snap.dimensions,
            timeEstimate: snap.timeEstimate,
            lastSentSha256: snap.lastSentSha256,
            forceRepeat,
            safetyWarning,
            controllerOverride: snap.controllerOverride,
            dryRunStatus: snap.dryRunStatus,
            offlineSd: useOfflineSd,
          })
        : workbenchConfirmSendPrompt({
            workflow: workflowForPrompt,
            material: snap.material,
            thickness: snap.thickness,
            targetLabel: resolvedTargetLabel,
            dimensions: snap.dimensions,
            lastSentSha256: snap.lastSentSha256,
            forceRepeat,
            safetyWarning,
            controllerOverride: snap.controllerOverride,
            dryRunStatus: snap.dryRunStatus,
          });

    const token = {
      workflowId: expectedWorkflowId,
      signature: snap.currentSignature,
      dialogId: null,
      invalidated: false,
    };
    activeConfirmRef.current = token;
    const confirmPromise =
      snap.confirmStyle === "sheet"
        ? showConfirmRef.current(prompt.message, prompt)
        : showConfirmRef.current(prompt.message, {
            title: prompt.title,
            tone: "warning",
            danger: prompt.danger,
            requireCheck: prompt.requireCheck,
            confirmText: prompt.confirmText,
            cancelText: "取消",
            origin: prompt.origin,
            defaultFocus: "cancel",
          });
    const opened = getCurrentDialog();
    if (opened) token.dialogId = opened.id;

    let confirmed = false;
    try {
      confirmed = Boolean(await confirmPromise);
    } finally {
      if (activeConfirmRef.current === token) activeConfirmRef.current = null;
    }
    if (!confirmed || token.invalidated) {
      latestRef.current.onLog?.(
        "DISPATCH",
        token.invalidated ? "确认期间预览已变动，本次确认已作废" : "已取消本次开刻确认，机器未启动",
        "info",
      );
      return false;
    }

    const launchId = await createLaunchId();
    if (!launchId) {
      void showAlertRef.current(GENERATION_UNAVAILABLE, { tone: "warning" });
      return false;
    }
    if (abandonedByEstop(pressCount, "本次发送")) return false;
    if (isActiveOverlayStatus(overlayStatusRef.current)) return false;
    const dryRunMismatchAfterConfirm = dryRunChangedDuringConfirmReason(
      dryRunAtConfirm,
      latestRef.current.dryRunStatus,
    );
    if (dryRunMismatchAfterConfirm) {
      latestRef.current.onLog?.("GATE", dryRunMismatchAfterConfirm, "warn");
      void showAlertRef.current(dryRunMismatchAfterConfirm, {
        title: "空跑状态已变化 · 拦截发送",
        tone: "warning",
      });
      return false;
    }
    if (
      previewBusyRef?.current
      || previewStaleRef?.current
      || workflowRef?.current?.workflow_id !== expectedWorkflowId
    ) {
      latestRef.current.onLog?.("GATE", "确认期间参数或预览已变更，已拦截旧刀路发送", "warn");
      void showAlertRef.current("确认期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
        title: "预览已过期 · 已拦截旧刀路",
        tone: "warning",
      });
      return false;
    }

    if (sendInFlightRef.current) return false;
    sendInFlightRef.current = true;
    const prevOverlayStatus = overlayStatusRef.current;
    // 确认后立刻锁入 preparing，消除自动握手期间按钮仍可重复点击导致的双发窗口
    overlayStatusRef.current = "preparing";
    setOverlayStatus("preparing");
    try {
      const deviceConnection = deviceConnectionRef?.current;
      if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        return false;
      }
      if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        latestRef.current.onLog?.("GATE", "确认期间连接目标已变更，已拦截发送", "warn");
        void showAlertRef.current("确认期间目标设备已变更，请核对设备后再重新点击开始雕刻。", {
          title: "目标设备已变更 · 拦截发送",
          tone: "warning",
        });
        return false;
      }
      let isConnected = connectionStatusRef?.current?.connected;
      if (!isConnected && typeof latestRef.current.verifyConnectionBeforeSend === "function") {
        latestRef.current.onLog?.("GATE", "检测到硬件尚未握手，正在自动执行快速握手校验...", "info");
        isConnected = await latestRef.current.verifyConnectionBeforeSend();
        if (abandonedByEstop(pressCount, "本次发送")) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          return false;
        }
        if (
          previewBusyRef?.current
          || previewStaleRef?.current
          || workflowRef?.current?.workflow_id !== expectedWorkflowId
        ) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", "自动握手期间参数或预览已变更，已拦截旧刀路发送", "warn");
          void showAlertRef.current("自动握手期间内容或工艺参数已修改，已拦截旧刀路发送！请等待新预览。", {
            title: "预览已过期 · 已拦截旧刀路",
            tone: "warning",
          });
          return false;
        }
        if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          return false;
        }
        if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", "自动握手期间连接目标已变更，已拦截发送", "warn");
          void showAlertRef.current("握手校验期间目标设备已变更，请核对设备后再重新点击开始雕刻。", {
            title: "目标设备已变更 · 拦截发送",
            tone: "warning",
          });
          return false;
        }
        const dryRunMismatchAfterConnect = dryRunChangedDuringConfirmReason(
          dryRunAtConfirm,
          latestRef.current.dryRunStatus,
        );
        if (dryRunMismatchAfterConnect) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", dryRunMismatchAfterConnect, "warn");
          void showAlertRef.current(dryRunMismatchAfterConnect, {
            title: "空跑状态已变化 · 拦截发送",
            tone: "warning",
          });
          return false;
        }
      }

      if (!isConnected) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        const curForm = connectionFormRef?.current;
        const hint =
          curForm?.connection_mode === "serial"
            ? `未检测到有效串口连接（当前串口: ${curForm.port || "未选择"}）。请确保 USB 数据线已插入且驱动正常！`
            : `未检测到网络控制器连接（当前设备: ${curForm?.network_host || "未填写 IP"}:${curForm?.network_telnet_port}）。请确保控制器已开机且局域网可达！`;
        latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${hint}`, "error");
        void showAlertRef.current(hint, { title: "发送失败 · 设备未连接", tone: "error", confirmText: "知道了" });
        return false;
      }
      if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        const reason = externalMachineBusyReason(connectionStatusRef?.current);
        latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${reason}`, "warn");
        void showAlertRef.current(reason, { title: "发送失败 · 激光机正在运行", tone: "warning", confirmText: "知道了" });
        return false;
      }
      const otherJobReasonAfterConnect = otherActiveJobBusyReason(latestRef.current.activeJobs, {
        activeWorkflowId: activeWorkflowIdRef.current,
        isJobActive: false,
      });
      if (otherJobReasonAfterConnect) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        latestRef.current.onLog?.("GATE", `发送被安全门禁拦截：${otherJobReasonAfterConnect}`, "warn");
        void showAlertRef.current(otherJobReasonAfterConnect, { title: "激光机正在运行", tone: "warning", confirmText: "知道了" });
        return false;
      }

      if (!forceRepeat && needsRepeat()) {
        overlayStatusRef.current = prevOverlayStatus;
        setOverlayStatus(prevOverlayStatus);
        void showAlertRef.current("确认期间同一图案已登记，请重新确认换料或挪位置。", { tone: "warning" });
        return false;
      }
      lastLoggedPctRef.current = -1;
      latestRef.current.onLog?.("DISPATCH", "安全门禁校验通过，开始逐行下发加工指令...", "info");

      const liveDeviceConnection = deviceConnectionRef?.current;
      const sendExtras = {
        launch_id: launchId,
        ...(useOfflineSd ? { offline_sd: true } : {}),
        ...(dryRunAtConfirm ? { require_dry_run: true } : {}),
      };
      const payload = buildConfirmSendPayload(
        expectedWorkflowId,
        workbenchConnectionFields(liveDeviceConnection),
        sendExtras,
      );
      // 开刻新任务前清空上一件残留的进度、断点与状态提示，防止失败或结果未知时把上一件断点串给新任务
      sendProgressRef.current = null;
      setSendProgress(null);
      setPollSafetyNotice("");
      activeWorkflowIdRef.current = expectedWorkflowId;
      activeWorkflowRef.current = workflowForPrompt;
      setActiveWorkflowId(expectedWorkflowId);
      design.launchId = launchId;
      trackInFlightRef.current(expectedWorkflowId, estopTargetArgs(connectionFormRef?.current));

      try {
        const res = await postJsonRef.current("/api/workflow", payload);
        if (isApprovalRequiredResponse(res)) {
          settleInFlightRef.current(expectedWorkflowId);
          activeWorkflowIdRef.current = "";
          activeWorkflowRef.current = null;
          setActiveWorkflowId("");
          const msg = approvalPendingMessage(res, "开始雕刻");
          overlayStatusRef.current = "pending";
          setOverlayStatus("pending");
          latestRef.current.onLog?.("DISPATCH", msg, "warn");
          void showAlertRef.current(msg, { title: "等待桌面审批", tone: "info" });
          watchApproval(design, res);
          return false;
        }
        if (res?.ok && res.data?.success) {
          indeterminateWorkflowIdsRef.current.delete(expectedWorkflowId);
          registerLaunchedDesign(design, res.data.result);
          const sr = res.data.result?.send_result || {};
          const resolvedTarget = estopTargetFromDescription(sr.target);
          if (resolvedTarget) trackInFlightRef.current(expectedWorkflowId, resolvedTarget);
          const total = sr.total_lines || latestRef.current.gcodeLineCount;
          const parsedProgress = sendProgressFromResult(sr);
          const initialProgress = parsedProgress
            ? { ...parsedProgress, sent: 0, total }
            : { sent: 0, total, target: sr.target || "" };
          setSendProgress(initialProgress);
          if (Array.isArray(initialProgress.warnings)) {
            for (const warn of initialProgress.warnings) {
              latestRef.current.onLog?.("GATE", warn, "warn");
            }
          }
          latestRef.current.onLog?.("STREAM", `进度同步: 0% (0 / ${total} 行)`, "info");
          overlayStatusRef.current = "running";
          setOverlayStatus("running");
          startStatusPolling(expectedWorkflowId, initialProgress, { launchId, design, awaitingLaunch: false });
          latestRef.current.onSendAccepted?.(res.data.result);
          return true;
        }
        if (isLaunchResultUnsure(res)) {
          // 请求没有回音：按“结果未知”处理，绝不报失败、不放开重发，保留停止与急停绑定，并允许收起弹层
          const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
          const unknownProgress = sendProgressForUnknownResult(null, latestRef.current.gcodeLineCount, canonicalTarget);
          sendProgressRef.current = unknownProgress;
          setSendProgress(unknownProgress);
          const warn = "状态未知：发送请求断连或超时，后端可能已开始加工，正在按启动编号核实，请勿重复发送；必要时请按急停。";
          overlayStatusRef.current = "running";
          setOverlayStatus("running");
          setPollSafetyNotice(warn);
          latestRef.current.onLog?.("DISPATCH", warn, "warn");
          void showAlertRef.current(warn, { title: "发送结果未知 · 禁止盲目重发", tone: "warning" });
          startStatusPolling(expectedWorkflowId, unknownProgress, { launchId, design, awaitingLaunch: true });
          return false;
        }

        settleInFlightRef.current(expectedWorkflowId);
        const sendError = parseConfirmSendError(res, "发送门禁拦截或连接失败");
        const isMachineMismatch = sendError.kind === "preview_machine_mismatch";
        if (isMachineMismatch) {
          activeWorkflowIdRef.current = "";
          activeWorkflowRef.current = null;
          setActiveWorkflowId("");
        }
        const nextStatus = isMachineMismatch ? "pending" : "failed";
        overlayStatusRef.current = nextStatus;
        setOverlayStatus(nextStatus);
        latestRef.current.onLog?.("DISPATCH", sendError.message, isMachineMismatch ? "warn" : "error");
        void showAlertRef.current(sendError.message, {
          title: sendError.title,
          tone: isMachineMismatch ? "warning" : "error",
        });
        return false;
      } catch (e) {
        const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
        const unknownProgress = sendProgressForUnknownResult(null, latestRef.current.gcodeLineCount, canonicalTarget);
        sendProgressRef.current = unknownProgress;
        setSendProgress(unknownProgress);
        const warn = `状态未知：发送网络异常（${e.message}），后端可能已启动任务，正在按启动编号核实，请勿重复发送。`;
        overlayStatusRef.current = "running";
        setOverlayStatus("running");
        setPollSafetyNotice(warn);
        latestRef.current.onLog?.("DISPATCH", warn, "warn");
        startStatusPolling(expectedWorkflowId, unknownProgress, { launchId, design, awaitingLaunch: true });
        return false;
      }
    } finally {
      sendInFlightRef.current = false;
    }
  }, [
    abandonedByEstop,
    blockIfConnectedElsewhere,
    connectionFormRef,
    connectionStatusRef,
    deviceConnectionRef,
    previewBusyRef,
    previewStaleRef,
    setWorkflow,
    startStatusPolling,
    watchApproval,
    workflowRef,
  ]);

  const startSend = useCallback(() => {
    if (sendInFlightRef.current) return undefined;
    return runExclusive(confirmSendFlowRef, confirmSendFlow);
  }, [confirmSendFlow]);

  const resumeSendFlow = useCallback(
    async (targetInput = "") => {
      const externalObj = targetInput && typeof targetInput === "object" ? targetInput : null;
      const externalWorkflow = externalObj
        ? (externalObj.workflow?.workflow_id ? externalObj.workflow : (externalObj.workflow_id ? externalObj : null))
        : null;
      const explicitId = typeof targetInput === "string"
        ? targetInput.trim()
        : String(externalWorkflow?.workflow_id || "").trim();

      if (isActiveOverlayStatus(overlayStatusRef.current)) {
        if (externalWorkflow) {
          const msg = "上一件任务仍在雕刻（或结果未知待确认），请等它完成或停稳后再继续。";
          latestRef.current.onLog?.("GATE", `续雕被安全门禁拦截：${msg}`, "warn");
          void showAlertRef.current(msg, { title: "激光机正在运行", tone: "warning" });
        }
        return false;
      }

      const targetWfId = explicitId || activeWorkflowIdRef.current || workflowRef?.current?.workflow_id || "";
      if (!targetWfId) return false;
      const isSameAsCurrentDraft = Boolean(workflowRef?.current?.workflow_id && workflowRef.current.workflow_id === targetWfId);
      const targetWorkflow =
        externalWorkflow
        || (activeWorkflowRef.current?.workflow_id === targetWfId ? activeWorkflowRef.current : null)
        || (isSameAsCurrentDraft ? workflowRef?.current : null);
      if (!targetWorkflow) return false;

      if (isSameAsCurrentDraft && (previewBusyRef?.current || previewStaleRef?.current)) {
        latestRef.current.onLog?.("GATE", "参数已改动，当前中断任务已过期，禁止带新参数续雕旧刀路", "warn");
        void showAlertRef.current(
          "内容或设置已经改了，不能直接接着刻旧的！请重新生成预览或改回原设置。",
          { title: "设置已改 · 不能接着刻", tone: "warning" },
        );
        return false;
      }

      const targetProgress =
        externalObj?.progress
        || (externalWorkflow ? sendProgressFromResult(externalWorkflow.send_result) : sendProgressRef.current);
      const targetStatus =
        externalObj?.status
        || (externalWorkflow?.status ? String(externalWorkflow.status).toLowerCase() : overlayStatusRef.current);

      const pressCount = estopPressCount();
      const dryRunFlag = latestRef.current.dryRunStatus ? Boolean(latestRef.current.dryRunStatus.enabled) : undefined;
      const dryBlocked = getDryRunResumeBlockedMessage(targetProgress, targetStatus, dryRunFlag);
      if (dryBlocked) {
        latestRef.current.onLog?.("GATE", `续雕被安全门禁拦截：${dryBlocked}`, "warn");
        void showAlertRef.current(dryBlocked, { title: "无法接着刻", tone: "warning" });
        return false;
      }
      if (!canResumeJob(targetProgress, targetStatus, dryRunFlag)) {
        if (externalWorkflow) {
          void showAlertRef.current("这个任务没有可用的断点记录，请点「从头刻」重新生成预览。", {
            title: "无法接着刻",
            tone: "warning",
          });
        }
        return false;
      }

      if (blockIfConnectedElsewhere("无法接着刻 · 所选通道未连接")) return false;
      const otherJobReasonBeforeResume = otherActiveJobBusyReason(latestRef.current.activeJobs, {
        activeWorkflowId: activeWorkflowIdRef.current,
        isJobActive: false,
      });
      if (otherJobReasonBeforeResume) {
        latestRef.current.onLog?.("GATE", `续雕被安全门禁拦截：${otherJobReasonBeforeResume}`, "warn");
        void showAlertRef.current(otherJobReasonBeforeResume, { title: "无法接着刻 · 激光机正在运行", tone: "warning" });
        return false;
      }
      if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
        const reason = externalMachineBusyReason(connectionStatusRef?.current);
        latestRef.current.onLog?.("GATE", `续雕被安全门禁拦截：${reason}`, "warn");
        void showAlertRef.current(reason, { title: "无法接着刻 · 激光机正在运行", tone: "warning" });
        return false;
      }
      if (!connectionStatusRef?.current?.connected && typeof latestRef.current.verifyConnectionBeforeSend !== "function") {
        void showAlertRef.current("请先连接雕刻机，再从断点接着刻。", { title: "未连接雕刻机", tone: "warning" });
        return false;
      }

      const liveForm = connectionFormRef?.current;
      const expectedTargetKey = connectionTargetKey(liveForm);
      const startLine = getResumeStartLine(targetProgress);
      const totalLines = targetProgress?.total || targetWorkflow.artifacts?.gcode_lines || 0;
      const targetName = drawTargetReady(liveForm) ? drawTargetLabel(liveForm) : "";
      const safetyWarning = resolveSoftLimitSendWarning(liveForm, undefined, connectionStatusRef?.current);
      const resolvedTargetLabel =
        targetName
        || (liveForm?.connection_mode === "serial"
          ? liveForm.port || "未选串口"
          : `${liveForm?.network_host || "未填 IP"}:${liveForm?.network_telnet_port}`);
      const snap = latestRef.current;
      const dryRunAtConfirm = isDryRunEnabled(snap.dryRunStatus);
      const resumeMaterial = targetWorkflow.artifacts?.material || targetWorkflow.input?.material || snap.material;
      const resumeThickness = targetWorkflow.artifacts?.thickness_mm ?? targetWorkflow.input?.thickness_mm ?? snap.thickness;
      const resumeSurfaceOnly = Boolean(
        targetWorkflow.artifacts?.surface_entry || (isSameAsCurrentDraft && snap.surfaceOnlyMaterial),
      );

      const design = freezeLaunchedDesign({ workflowId: targetWfId, record: targetWorkflow });
      // 续雕沿用已证实的断点与原位，只有执行结果不明时追加核实。
      const needsRepeat = () => indeterminateWorkflowIdsRef.current.has(targetWfId) || isUncertainDesign(design);
      const forceRepeatResume = needsRepeat();
      const resumePrompt =
        snap.confirmStyle === "sheet"
          ? buildMakeResumeDialogOptions({
              workflow: targetWorkflow,
              material: resumeMaterial,
              thickness: resumeThickness,
              surfaceOnly: resumeSurfaceOnly,
              targetLabel: resolvedTargetLabel,
              startLine,
              totalLines,
              safetyWarning,
              sendWarnings: targetProgress?.warnings,
              controllerOverride: snap.controllerOverride,
              dryRunStatus: snap.dryRunStatus,
              forceRepeat: forceRepeatResume,
            })
          : workbenchResumeSendPrompt({
              workflow: targetWorkflow,
              material: resumeMaterial,
              thickness: resumeThickness,
              targetLabel: resolvedTargetLabel,
              startLine,
              totalLines,
              safetyWarning,
              sendWarnings: targetProgress?.warnings,
              controllerOverride: snap.controllerOverride,
              dryRunStatus: snap.dryRunStatus,
              forceRepeat: forceRepeatResume,
            });

      const token = {
        workflowId: isSameAsCurrentDraft ? targetWfId : "",
        signature: isSameAsCurrentDraft ? snap.currentSignature : "",
        dialogId: null,
        invalidated: false,
      };
      activeConfirmRef.current = token;
      const confirmPromise =
        snap.confirmStyle === "sheet"
          ? showConfirmRef.current(resumePrompt.message, resumePrompt)
          : showConfirmRef.current(resumePrompt.message, {
              title: resumePrompt.title,
              tone: "warning",
              danger: resumePrompt.danger,
              requireCheck: resumePrompt.requireCheck,
              confirmText: resumePrompt.confirmText,
              cancelText: "取消",
              defaultFocus: "cancel",
            });
      const opened = getCurrentDialog();
      if (opened) token.dialogId = opened.id;

      let confirmed = false;
      try {
        confirmed = Boolean(await confirmPromise);
      } finally {
        if (activeConfirmRef.current === token) activeConfirmRef.current = null;
      }
      if (!confirmed || token.invalidated) {
        latestRef.current.onLog?.("DISPATCH", "已取消断点续雕确认，机器未启动", "info");
        return false;
      }
      const launchId = await createLaunchId();
      if (!launchId) {
        void showAlertRef.current(GENERATION_UNAVAILABLE, { tone: "warning" });
        return false;
      }
      if (abandonedByEstop(pressCount, "断点续雕")) return false;
      if (isActiveOverlayStatus(overlayStatusRef.current)) return false;
      const resumeDryRunMismatch = dryRunChangedDuringConfirmReason(
        dryRunAtConfirm,
        latestRef.current.dryRunStatus,
      );
      if (resumeDryRunMismatch) {
        latestRef.current.onLog?.("GATE", resumeDryRunMismatch, "warn");
        void showAlertRef.current(resumeDryRunMismatch, {
          title: "空跑状态已变化 · 拦截续雕",
          tone: "warning",
        });
        return false;
      }
      if (
        isSameAsCurrentDraft
        && (previewBusyRef?.current
          || previewStaleRef?.current
          || workflowRef?.current?.workflow_id !== targetWfId)
      ) {
        latestRef.current.onLog?.("GATE", "确认期间参数已改动，已拦截旧刀路续雕", "warn");
        void showAlertRef.current("确认期间设置已经改了，已拦下，不能接着刻旧的。", { title: "设置已改 · 不能接着刻", tone: "warning" });
        return false;
      }

      if (sendInFlightRef.current) return false;
      sendInFlightRef.current = true;
      const prevOverlayStatus = overlayStatusRef.current;
      const prevActiveWorkflowId = activeWorkflowIdRef.current;
      const prevActiveWorkflow = activeWorkflowRef.current;
      overlayStatusRef.current = "preparing";
      setOverlayStatus("preparing");
      try {
        const deviceConnection = deviceConnectionRef?.current;
        if (blockIfConnectedElsewhere("无法接着刻 · 所选通道未连接")) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          return false;
        }
        if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          latestRef.current.onLog?.("GATE", "确认期间连接目标已变更，已拦截续雕", "warn");
          void showAlertRef.current("确认期间目标设备已经换了，请核对设备后再试。", {
            title: "目标设备已变 · 不能接着刻",
            tone: "warning",
          });
          return false;
        }
        let isConnected = connectionStatusRef?.current?.connected;
        if (!isConnected && typeof latestRef.current.verifyConnectionBeforeSend === "function") {
          latestRef.current.onLog?.("GATE", "正在自动执行快速握手校验...", "info");
          isConnected = await latestRef.current.verifyConnectionBeforeSend();
          if (abandonedByEstop(pressCount, "断点续雕")) {
            overlayStatusRef.current = prevOverlayStatus;
            setOverlayStatus(prevOverlayStatus);
            return false;
          }
          if (
            isSameAsCurrentDraft
            && (previewBusyRef?.current
              || previewStaleRef?.current
              || workflowRef?.current?.workflow_id !== targetWfId)
          ) {
            overlayStatusRef.current = prevOverlayStatus;
            setOverlayStatus(prevOverlayStatus);
            latestRef.current.onLog?.("GATE", "自动握手期间参数已改动，已拦截旧刀路续雕", "warn");
            void showAlertRef.current("自动握手期间设置已经改了，已拦下，不能接着刻旧的。", {
              title: "设置已改 · 不能接着刻",
              tone: "warning",
            });
            return false;
          }
          if (blockIfConnectedElsewhere("无法接着刻 · 所选通道未连接")) {
            overlayStatusRef.current = prevOverlayStatus;
            setOverlayStatus(prevOverlayStatus);
            return false;
          }
          if (connectionTargetKey(connectionFormRef?.current) !== expectedTargetKey) {
            overlayStatusRef.current = prevOverlayStatus;
            setOverlayStatus(prevOverlayStatus);
            latestRef.current.onLog?.("GATE", "自动握手期间连接目标已变更，已拦截续雕", "warn");
            void showAlertRef.current("握手校验期间目标设备已经换了，请核对设备后再试。", {
              title: "目标设备已变 · 不能接着刻",
              tone: "warning",
            });
            return false;
          }
          const resumeDryRunAfterConnect = dryRunChangedDuringConfirmReason(
            dryRunAtConfirm,
            latestRef.current.dryRunStatus,
          );
          if (resumeDryRunAfterConnect) {
            overlayStatusRef.current = prevOverlayStatus;
            setOverlayStatus(prevOverlayStatus);
            latestRef.current.onLog?.("GATE", resumeDryRunAfterConnect, "warn");
            void showAlertRef.current(resumeDryRunAfterConnect, {
              title: "空跑状态已变化 · 拦截续雕",
              tone: "warning",
            });
            return false;
          }
        }
        if (!isConnected) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          void showAlertRef.current("未检测到控制器连接，请确认设备已开机并完成握手！", { title: "无法接着刻", tone: "error" });
          return false;
        }
        if (isExternalMachineBusy(connectionStatusRef?.current, false)) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          const reason = externalMachineBusyReason(connectionStatusRef?.current);
          latestRef.current.onLog?.("GATE", `续雕被安全门禁拦截：${reason}`, "warn");
          void showAlertRef.current(reason, { title: "无法接着刻 · 激光机正在运行", tone: "warning" });
          return false;
        }

        if (!forceRepeatResume && needsRepeat()) {
          overlayStatusRef.current = prevOverlayStatus;
          setOverlayStatus(prevOverlayStatus);
          void showAlertRef.current("确认期间同一图案已登记，请重新确认换料或挪位置。", { tone: "warning" });
          return false;
        }
        latestRef.current.onLog?.("DISPATCH", `正在从第 ${startLine} 行发起断点续雕，剩余代码即将继续流式下发...`, "info");

        const liveDeviceConnection = deviceConnectionRef?.current;
        const payload = {
          action: "resume",
          workflow_id: targetWfId,
          confirmed: true,
          launch_id: launchId,
          ...(dryRunAtConfirm ? { require_dry_run: true } : {}),
          ...workbenchConnectionFields(liveDeviceConnection),
        };
        const resumeFallback = {
          status: targetStatus || "cancelled",
          progress: targetProgress,
          workflow: targetWorkflow,
        };
        activeWorkflowIdRef.current = targetWfId;
        activeWorkflowRef.current = targetWorkflow;
        setActiveWorkflowId(targetWfId);
        design.launchId = launchId;
        trackInFlightRef.current(targetWfId, estopTargetArgs(connectionFormRef?.current));

        try {
          const res = await postJsonRef.current("/api/workflow", payload);
          if (isApprovalRequiredResponse(res)) {
            settleInFlightRef.current(targetWfId);
            activeWorkflowIdRef.current = prevActiveWorkflowId;
            activeWorkflowRef.current = prevActiveWorkflow;
            setActiveWorkflowId(prevActiveWorkflowId);
            const msg = approvalPendingMessage(res, "断点续雕");
            overlayStatusRef.current = prevOverlayStatus;
            setOverlayStatus(prevOverlayStatus);
            latestRef.current.onLog?.("DISPATCH", msg, "warn");
            void showAlertRef.current(msg, { title: "等待桌面审批", tone: "info" });
            watchApproval(design, res);
            return false;
          }
          if (res?.ok && res.data?.success) {
            indeterminateWorkflowIdsRef.current.delete(targetWfId);
            registerLaunchedDesign(design, res.data.result);
            const sr = res.data.result?.send_result || {};
            const resolvedTarget = estopTargetFromDescription(sr.target);
            if (resolvedTarget) trackInFlightRef.current(targetWfId, resolvedTarget);
            const total = sr.total_lines || targetProgress?.total || sendProgressRef.current?.total || 0;
            const sent = sr.lines_sent || targetProgress?.sent || sendProgressRef.current?.sent || 0;
            const nextProgress = sendProgressFromResult(sr) || { sent, total, target: sr.target || "" };
            sendProgressRef.current = nextProgress;
            setSendProgress(nextProgress);
            if (Array.isArray(nextProgress.warnings)) {
              for (const warn of nextProgress.warnings) {
                latestRef.current.onLog?.("GATE", warn, "warn");
              }
            }
            latestRef.current.onLog?.("STREAM", `断点续雕已启动：正在从第 ${startLine}/${total} 行继续执行`, "ok");
            overlayStatusRef.current = "running";
            setOverlayStatus("running");
            startStatusPolling(targetWfId, nextProgress, { launchId, design, awaitingLaunch: false });
            latestRef.current.onSendAccepted?.(res.data.result);
            return true;
          }
          if (isLaunchResultUnsure(res)) {
            const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
            // A5：换任务接着刻时必须按 targetProgress 计算未知进度，绝不能复用上一件任务的 prev
            const unknownProgress = sendProgressForUnknownResult(
              targetProgress,
              totalLines || latestRef.current.gcodeLineCount,
              canonicalTarget,
            );
            sendProgressRef.current = unknownProgress;
            setSendProgress(unknownProgress);
            const warn = "状态未知：接着刻的请求断连或超时，后端可能已经继续加工了，正在按启动编号核实，别重复点；必要时请按急停。";
            overlayStatusRef.current = "running";
            setOverlayStatus("running");
            setPollSafetyNotice(warn);
            latestRef.current.onLog?.("DISPATCH", warn, "warn");
            void showAlertRef.current(warn, { title: "接着刻结果未知 · 别重复点", tone: "warning" });
            startStatusPolling(targetWfId, unknownProgress, {
              launchId,
              design,
              awaitingLaunch: true,
              resumeFallback,
            });
            return false;
          }

          settleInFlightRef.current(targetWfId);
          overlayStatusRef.current = "failed";
          setOverlayStatus("failed");
          const reason = res?.data?.result || "无法接着刻";
          latestRef.current.onLog?.("DISPATCH", reason, "error");
          void showAlertRef.current(reason, { title: "无法接着刻", tone: "error" });
          return false;
        } catch (e) {
          const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
          const unknownProgress = sendProgressForUnknownResult(
            targetProgress,
            totalLines || latestRef.current.gcodeLineCount,
            canonicalTarget,
          );
          sendProgressRef.current = unknownProgress;
          setSendProgress(unknownProgress);
          const warn = `状态未知：恢复发送网络异常（${e.message}），后端可能已启动续雕，正在按启动编号核实，请勿重复续雕。`;
          overlayStatusRef.current = "running";
          setOverlayStatus("running");
          setPollSafetyNotice(warn);
          latestRef.current.onLog?.("DISPATCH", warn, "warn");
          startStatusPolling(targetWfId, unknownProgress, {
            launchId,
            design,
            awaitingLaunch: true,
            resumeFallback,
          });
          return false;
        }
      } finally {
        sendInFlightRef.current = false;
      }
    },
    [
      abandonedByEstop,
      blockIfConnectedElsewhere,
      connectionFormRef,
      connectionStatusRef,
      deviceConnectionRef,
      previewBusyRef,
      previewStaleRef,
      startStatusPolling,
      watchApproval,
      workflowRef,
    ],
  );

  const resumeSend = useCallback(
    async (targetInput = "") => {
      if (sendInFlightRef.current) return undefined;
      return runExclusive(resumeSendFlowRef, () => resumeSendFlow(targetInput));
    },
    [resumeSendFlow],
  );

  // 取消明确指向正在跑的任务编号 `activeWorkflowId`，绝不误取消正在编辑的新草稿；忽略 React onClick 事件对象
  const cancelJob = useCallback(
    async (explicitWorkflowId = "") => {
      const explicitId = typeof explicitWorkflowId === "string" ? explicitWorkflowId.trim() : "";
      const wfId = explicitId || activeWorkflowIdRef.current || workflowRef?.current?.workflow_id || "";
      if (!wfId) return false;
      const confirmed = await showConfirmRef.current(
        "将停止后续刀路发送并走安全停机序列，记录当前已完成行号以便之后断点续雕。\n（若遇紧急异常请直接点红色「0x18 急停」或按机器实体急停）",
        {
          title: "暂停并取消当前雕刻",
          tone: "warning",
          confirmText: "取消加工",
          cancelText: "继续雕刻",
        },
      );
      if (!confirmed) return false;
      try {
        const res = await postJsonRef.current("/api/workflow", {
          action: "cancel",
          workflow_id: wfId,
        });
        if (res?.ok && res.data?.success) {
          latestRef.current.onLog?.(
            "CANCEL",
            "已发出取消请求，等待控制器停稳并更新断点状态（请求发出不等于机器已物理停机）",
            "warn",
          );
          return true;
        }
        const reason = res?.data?.result || "取消请求未成功";
        latestRef.current.onLog?.("CANCEL", reason, "error");
        void showAlertRef.current(reason, { title: "取消未成功", tone: "error" });
        return false;
      } catch (e) {
        latestRef.current.onLog?.("CANCEL", `取消请求异常: ${e.message}`, "error");
        return false;
      }
    },
    [workflowRef],
  );

  const isPreparing = overlayStatus === "preparing";
  const isJobActive = isActiveOverlayStatus(overlayStatus);
  const canResume =
    Boolean(activeWorkflowId)
    && canResumeJob(sendProgress, overlayStatus, dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined);
  const canResumeCurrentDraft = Boolean(currentWorkflowId && activeWorkflowId === currentWorkflowId && canResume);

  return {
    activeWorkflowId,
    isPreparing,
    isJobActive,
    overlayStatus,
    setOverlayStatus,
    sendProgress,
    setSendProgress,
    pollSafetyNotice,
    setPollSafetyNotice,
    canResume,
    canResumeCurrentDraft,
    startSend,
    resumeSend,
    cancelJob,
    stopPolling,
    lastSentSha256,
    setLastSentSha256,
    resetRunState,
  };
}
