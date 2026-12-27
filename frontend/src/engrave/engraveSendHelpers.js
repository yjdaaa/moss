import { sendProgressFromResult } from "../shared/job/estopResumeState.js";
import { LAST_SENT_SHA_KEY, loadLastAcceptedFingerprint } from "../shared/job/repeatSendGuard.js";
import {
  workbenchConfirmSendPrompt,
  workbenchConnectionFields,
  workbenchResumeSendPrompt,
} from "../shared/engrave/workbenchParams.js";
import { buildMakeConfirmDialogOptions, buildMakeResumeDialogOptions } from "./makeConfirmPrompt.js";

export const ACTIVE_OVERLAY_STATUSES = new Set(["preparing", "running", "sending", "awaiting_completion"]);

export function isActiveOverlayStatus(status) {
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

export function readInitialLastSentSha() {
  try {
    const legacy = globalThis.localStorage?.getItem(LAST_SENT_SHA_KEY) || "";
    if (legacy) return legacy;
    return loadLastAcceptedFingerprint(globalThis.localStorage) || "";
  } catch {
    return "";
  }
}

export function resolveTargetDisplayLabel(liveForm, targetName) {
  return (
    targetName
    || (liveForm?.connection_mode === "serial"
      ? liveForm.port || "未选串口"
      : `${liveForm?.network_host || "未填 IP"}:${liveForm?.network_telnet_port}`)
  );
}

export function formatNotConnectedHint(curForm) {
  return curForm?.connection_mode === "serial"
    ? `未检测到有效串口连接（当前串口: ${curForm.port || "未选择"}）。请确保 USB 数据线已插入且驱动正常！`
    : `未检测到网络控制器连接（当前设备: ${curForm?.network_host || "未填写 IP"}:${curForm?.network_telnet_port}）。请确保控制器已开机且局域网可达！`;
}

export function buildSendConfirmDialogArgs({
  confirmStyle,
  workflowForPrompt,
  material,
  thickness,
  surfaceOnlyMaterial,
  resolvedTargetLabel,
  dimensions,
  timeEstimate,
  lastSentSha256,
  forceRepeat,
  safetyWarning,
  controllerOverride,
  dryRunStatus,
  useOfflineSd,
}) {
  const prompt =
    confirmStyle === "sheet"
      ? buildMakeConfirmDialogOptions({
          workflow: workflowForPrompt,
          material,
          thickness,
          surfaceOnly: surfaceOnlyMaterial,
          targetLabel: resolvedTargetLabel,
          dimensions,
          timeEstimate,
          lastSentSha256,
          forceRepeat,
          safetyWarning,
          controllerOverride,
          dryRunStatus,
          offlineSd: useOfflineSd,
        })
      : workbenchConfirmSendPrompt({
          workflow: workflowForPrompt,
          material,
          thickness,
          targetLabel: resolvedTargetLabel,
          dimensions,
          lastSentSha256,
          forceRepeat,
          safetyWarning,
          controllerOverride,
          dryRunStatus,
        });
  return {
    message: prompt.message,
    options:
      confirmStyle === "sheet"
        ? prompt
        : {
            title: prompt.title,
            tone: "warning",
            danger: prompt.danger,
            requireCheck: prompt.requireCheck,
            confirmText: prompt.confirmText,
            cancelText: "取消",
            origin: prompt.origin,
            defaultFocus: "cancel",
          },
  };
}

export function buildResumeConfirmDialogArgs({
  confirmStyle,
  targetWorkflow,
  resumeMaterial,
  resumeThickness,
  resumeSurfaceOnly,
  resolvedTargetLabel,
  startLine,
  totalLines,
  safetyWarning,
  sendWarnings,
  controllerOverride,
  dryRunStatus,
  forceRepeatResume,
}) {
  const resumePrompt =
    confirmStyle === "sheet"
      ? buildMakeResumeDialogOptions({
          workflow: targetWorkflow,
          material: resumeMaterial,
          thickness: resumeThickness,
          surfaceOnly: resumeSurfaceOnly,
          targetLabel: resolvedTargetLabel,
          startLine,
          totalLines,
          safetyWarning,
          sendWarnings,
          controllerOverride,
          dryRunStatus,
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
          sendWarnings,
          controllerOverride,
          dryRunStatus,
          forceRepeat: forceRepeatResume,
        });
  return {
    message: resumePrompt.message,
    options:
      confirmStyle === "sheet"
        ? resumePrompt
        : {
            title: resumePrompt.title,
            tone: "warning",
            danger: resumePrompt.danger,
            requireCheck: resumePrompt.requireCheck,
            confirmText: resumePrompt.confirmText,
            cancelText: "取消",
            defaultFocus: "cancel",
          },
  };
}

export function resolveResumeTargetInput({
  targetInput,
  activeWorkflowId,
  activeWorkflow,
  draftWorkflow,
  sendProgress,
  overlayStatus,
}) {
  const externalObj = targetInput && typeof targetInput === "object" ? targetInput : null;
  const externalWorkflow = externalObj
    ? (externalObj.workflow?.workflow_id ? externalObj.workflow : (externalObj.workflow_id ? externalObj : null))
    : null;
  const explicitId = typeof targetInput === "string"
    ? targetInput.trim()
    : String(externalWorkflow?.workflow_id || "").trim();
  const targetWfId = explicitId || activeWorkflowId || draftWorkflow?.workflow_id || "";
  const isSameAsCurrentDraft = Boolean(draftWorkflow?.workflow_id && draftWorkflow.workflow_id === targetWfId);
  const targetWorkflow =
    externalWorkflow
    || (activeWorkflow?.workflow_id === targetWfId ? activeWorkflow : null)
    || (isSameAsCurrentDraft ? draftWorkflow : null);
  const targetProgress =
    externalObj?.progress
    || (externalWorkflow ? sendProgressFromResult(externalWorkflow.send_result) : sendProgress);
  const targetStatus =
    externalObj?.status
    || (externalWorkflow?.status ? String(externalWorkflow.status).toLowerCase() : overlayStatus);

  return {
    externalWorkflow,
    targetWfId,
    isSameAsCurrentDraft,
    targetWorkflow,
    targetProgress,
    targetStatus,
  };
}

export function buildResumeSendPayload({ targetWfId, launchId, dryRunAtConfirm, liveDeviceConnection }) {
  return {
    action: "resume",
    workflow_id: targetWfId,
    confirmed: true,
    launch_id: launchId,
    ...(dryRunAtConfirm ? { require_dry_run: true } : {}),
    ...workbenchConnectionFields(liveDeviceConnection),
  };
}

export function resolveInitialSendProgress(sr, fallbackTotal) {
  const total = sr.total_lines || fallbackTotal;
  const parsedProgress = sendProgressFromResult(sr);
  return {
    total,
    initialProgress: parsedProgress
      ? { ...parsedProgress, sent: 0, total }
      : { sent: 0, total, target: sr.target || "" },
  };
}

export function resolveInitialResumeProgress(sr, targetProgress, currentProgress) {
  const total = sr.total_lines || targetProgress?.total || currentProgress?.total || 0;
  const sent = sr.lines_sent || targetProgress?.sent || currentProgress?.sent || 0;
  return {
    total,
    nextProgress: sendProgressFromResult(sr) || { sent, total, target: sr.target || "" },
  };
}
