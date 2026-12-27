import { useRef } from "react";
import { showAlert } from "../../ui/appDialog.js";
import { checkDerivedDrawAdoption, drawFeedbackInputs } from "../../shared/engrave/drawConnection.js";
import { adoptRegisteredDrawRecord } from "../../shared/device/registrationState.js";
import { applyPreviewFingerprintSuccess } from "../../shared/job/repeatSendGuard.js";

/**
 * 画板派生预览采纳（两点对位 + 加工反馈调参）Hook：
 * - 递增 `previewActionSeqRef` 作废在途预览的结果，但不碰 `previewBusySeqRef` 避免按钮永久卡忙；
 * - 对位与反馈均按 `checkDerivedDrawAdoption` 核对当前任务未过期，且永不顺带触发 `confirm_send`。
 */
export function useDrawAdoption({
  workflowId,
  result,
  previewSnap,
  previewStale,
  hasAssignedLayers,
  previewActionSeqRef,
  buildDrawFormSig,
  setJobStatusUnknown,
  setWorkflowId,
  setResult,
  setPreviewSnap,
  setConfirmOpen,
  setRepeatSend,
  setCustomParams,
  setCustomPower,
  setCustomFeed,
  setCustomPasses,
  setStatus,
  onAdopted = null,
  showAlertFn = showAlert,
}) {
  const registrationSourceRef = useRef("");
  registrationSourceRef.current = result?.result?.registered_from || workflowId || "";

  function adoptRegistered(record) {
    // 对位请求返回前重新生成了画板预览时，迟到的结果指向旧任务，不能顶替新任务
    const adopted = adoptRegisteredDrawRecord(record, registrationSourceRef.current);
    if (adopted.error) {
      setStatus(adopted.error);
      void showAlertFn(adopted.error, { title: "对位结果不能用于画板", tone: "warning" });
      return;
    }
    const guard = checkDerivedDrawAdoption({
      workflow: record,
      currentWorkflowId: registrationSourceRef.current || workflowId,
      previewSnap,
      previewStale,
    });
    if (!guard.ok) {
      setStatus(guard.reason);
      void showAlertFn(guard.reason, { title: "对位结果已过期", tone: "warning" });
      return;
    }
    previewActionSeqRef.current += 1;
    setJobStatusUnknown(false);
    setWorkflowId(adopted.workflowId);
    setResult(adopted.result);
    setPreviewSnap(guard.inheritedSnap);
    setConfirmOpen(false);
    setRepeatSend((current) => applyPreviewFingerprintSuccess(current, adopted.fingerprint));
    setStatus(adopted.status);
    onAdopted?.(record);
  }

  const adoptFeedbackWorkflow = (workflow) => {
    const guard = checkDerivedDrawAdoption({
      workflow,
      currentWorkflowId: workflowId,
      previewSnap,
      previewStale,
    });
    if (!guard.ok) {
      setStatus(guard.reason);
      void showAlertFn(guard.reason, { title: "不能采用反馈调参", tone: "warning" });
      return;
    }
    previewActionSeqRef.current += 1;
    const fbInputs = !hasAssignedLayers ? drawFeedbackInputs(workflow) : null;
    if (fbInputs) {
      setCustomParams(true);
      setCustomPower(fbInputs.customPower);
      setCustomFeed(fbInputs.customFeed);
      setCustomPasses(fbInputs.customPasses);
    }
    const nextSnap = fbInputs
      ? { ...guard.inheritedSnap, formSig: buildDrawFormSig(fbInputs) }
      : guard.inheritedSnap;
    setWorkflowId(workflow.workflow_id);
    setResult({ success: true, result: workflow });
    setPreviewSnap(nextSnap);
    setConfirmOpen(false);
    setRepeatSend((current) => applyPreviewFingerprintSuccess(current, workflow.draw_lab?.content_fingerprint || ""));
    setStatus("调参预览已生成，尚未发送");
    onAdopted?.(workflow);
  };

  return {
    registrationSourceRef,
    adoptRegistered,
    adoptFeedbackWorkflow,
  };
}
