import { useCallback } from "react";
import { getCurrentDialog } from "../ui/appDialog.js";
import {
  createLaunchId,
  GENERATION_UNAVAILABLE,
  isLaunchResultUnsure,
} from "../shared/job/approvalJobMonitor.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../shared/job/approvalState.js";
import { dryRunChangedDuringConfirmReason, isDryRunEnabled } from "../shared/job/confirmSend.js";
import { connectionTargetKey, resolveSoftLimitSendWarning } from "../shared/device/deviceConnection.js";
import { drawTargetLabel, drawTargetReady } from "../shared/engrave/drawConnection.js";
import { estopPressCount } from "../shared/job/estopBus.js";
import { canResumeJob, getDryRunResumeBlockedMessage, getResumeStartLine } from "../shared/job/estopResumeState.js";
import {
  freezeLaunchedDesign,
  isUncertainDesign,
  registerLaunchedDesign,
} from "../shared/job/repeatSendGuard.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import {
  runExclusive,
  sendProgressForUnknownResult,
  workbenchCanonicalTarget,
} from "../shared/engrave/workbenchParams.js";
import {
  buildResumeConfirmDialogArgs,
  buildResumeSendPayload,
  isActiveOverlayStatus,
  otherActiveJobBusyReason,
  resolveInitialResumeProgress,
  resolveResumeTargetInput,
  resolveTargetDisplayLabel,
} from "./engraveSendHelpers.js";

/**
 * 断点续雕确认门禁、launch_id 生成、自动握手复查、发送与结果未知兜底子 Hook。
 * 确认前、确认后、自动握手后三点复核顺序与 `useEngraveSend` 主发送链严格一致。
 */
export function useEngraveResumeFlow({
  workflowRef,
  previewBusyRef,
  previewStaleRef,
  connectionFormRef,
  deviceConnectionRef,
  connectionStatusRef,
  overlayStatusRef,
  sendProgressRef,
  activeWorkflowIdRef,
  activeWorkflowRef,
  sendInFlightRef,
  resumeSendFlowRef,
  activeConfirmRef,
  latestRef,
  postJsonRef,
  showConfirmRef,
  showAlertRef,
  setOverlayStatus,
  setSendProgress,
  setPollSafetyNotice,
  setActiveWorkflowId,
  abandonedByEstop,
  blockIfConnectedElsewhere,
  startStatusPolling,
  watchApproval,
}) {
  const resumeSendFlow = useCallback(
    async (targetInput = "") => {
      const {
        externalWorkflow,
        targetWfId,
        isSameAsCurrentDraft,
        targetWorkflow,
        targetProgress,
        targetStatus,
      } = resolveResumeTargetInput({
        targetInput,
        activeWorkflowId: activeWorkflowIdRef.current,
        activeWorkflow: activeWorkflowRef.current,
        draftWorkflow: workflowRef?.current,
        sendProgress: sendProgressRef.current,
        overlayStatus: overlayStatusRef.current,
      });

      if (isActiveOverlayStatus(overlayStatusRef.current)) {
        if (externalWorkflow) {
          const msg = "上一件任务仍在雕刻（或结果未知待确认），请等它完成或停稳后再继续。";
          latestRef.current.onLog?.("GATE", `续雕被安全门禁拦截：${msg}`, "warn");
          void showAlertRef.current(msg, { title: "激光机正在运行", tone: "warning" });
        }
        return false;
      }

      if (!targetWfId || !targetWorkflow) return false;

      if (isSameAsCurrentDraft && (previewBusyRef?.current || previewStaleRef?.current)) {
        latestRef.current.onLog?.("GATE", "参数已改动，当前中断任务已过期，禁止带新参数续雕旧刀路", "warn");
        void showAlertRef.current(
          "内容或设置已经改了，不能直接接着刻旧的！请重新生成预览或改回原设置。",
          { title: "设置已改 · 不能接着刻", tone: "warning" },
        );
        return false;
      }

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
      const resolvedTargetLabel = resolveTargetDisplayLabel(liveForm, targetName);
      const snap = latestRef.current;
      const dryRunAtConfirm = isDryRunEnabled(snap.dryRunStatus);
      const resumeMaterial = targetWorkflow.artifacts?.material || targetWorkflow.input?.material || snap.material;
      const resumeThickness = targetWorkflow.artifacts?.thickness_mm ?? targetWorkflow.input?.thickness_mm ?? snap.thickness;
      const resumeSurfaceOnly = Boolean(
        targetWorkflow.artifacts?.surface_entry || (isSameAsCurrentDraft && snap.surfaceOnlyMaterial),
      );

      const design = freezeLaunchedDesign({ workflowId: targetWfId, record: targetWorkflow });
      // 续雕沿用已证实的断点与原位，只有执行结果不明时追加核实。
      const needsRepeat = () => isUncertainDesign(design);
      const forceRepeatResume = needsRepeat();
      const confirmArgs = buildResumeConfirmDialogArgs({
        confirmStyle: snap.confirmStyle,
        targetWorkflow,
        resumeMaterial,
        resumeThickness,
        resumeSurfaceOnly,
        resolvedTargetLabel,
        startLine,
        totalLines,
        safetyWarning,
        sendWarnings: targetProgress?.warnings,
        controllerOverride: snap.controllerOverride,
        dryRunStatus: snap.dryRunStatus,
        forceRepeatResume,
      });

      const token = {
        workflowId: isSameAsCurrentDraft ? targetWfId : "",
        signature: isSameAsCurrentDraft ? snap.currentSignature : "",
        dialogId: null,
        invalidated: false,
      };
      activeConfirmRef.current = token;
      const confirmPromise = showConfirmRef.current(confirmArgs.message, confirmArgs.options);
      const opened = getCurrentDialog();
      if (opened) token.dialogId = opened.id;

      let confirmed = false;
      try {
        confirmed = Boolean(await confirmPromise);
      } finally {
        if (activeConfirmRef.current === token) activeConfirmRef.current = null;
      }
      if (token.invalidated) {
        if (abandonedByEstop(pressCount, "断点续雕")) return false;
        latestRef.current.onLog?.("DISPATCH", "确认期间预览已变动，本次续雕确认已作废", "info");
        void showAlertRef.current("内容或参数刚更新，机器没有启动。请看一眼新预览，再点一次「接着刻」。", {
          title: "这次没有接着刻",
          tone: "warning",
        });
        return false;
      }
      if (!confirmed) {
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
        const payload = buildResumeSendPayload({
          targetWfId,
          launchId,
          dryRunAtConfirm,
          liveDeviceConnection,
        });
        const resumeFallback = {
          status: targetStatus || "cancelled",
          progress: targetProgress,
          workflow: targetWorkflow,
        };
        activeWorkflowIdRef.current = targetWfId;
        activeWorkflowRef.current = targetWorkflow;
        setActiveWorkflowId(targetWfId);
        design.launchId = launchId;

        try {
          const res = await postJsonRef.current("/api/workflow", payload);
          if (isApprovalRequiredResponse(res)) {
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
            registerLaunchedDesign(design, res.data.result);
            const sr = res.data.result?.send_result || {};
            const { total, nextProgress } = resolveInitialResumeProgress(
              sr,
              targetProgress,
              sendProgressRef.current,
            );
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
      overlayStatusRef,
      sendProgressRef,
      activeWorkflowIdRef,
      activeWorkflowRef,
      sendInFlightRef,
      activeConfirmRef,
      latestRef,
      postJsonRef,
      showConfirmRef,
      showAlertRef,
      setOverlayStatus,
      setSendProgress,
      setPollSafetyNotice,
      setActiveWorkflowId,
    ],
  );

  const resumeSend = useCallback(
    async (targetInput = "") => {
      if (sendInFlightRef.current) return undefined;
      return runExclusive(resumeSendFlowRef, () => resumeSendFlow(targetInput));
    },
    [resumeSendFlow, sendInFlightRef, resumeSendFlowRef],
  );

  return { resumeSend };
}
