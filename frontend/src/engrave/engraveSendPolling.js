import { useCallback } from "react";
import {
  applyJobPoll,
  jobSafetyNotice,
  launchIndeterminateMessage,
  launchNotStartedMessage,
  pollLaunchStatusAndVoid,
} from "../shared/job/approvalJobMonitor.js";
import { sendProgressFromResult } from "../shared/job/estopResumeState.js";
import { registerLaunchedDesign } from "../shared/job/repeatSendGuard.js";
import { TERMINAL_STATUSES } from "../state/statusNormalize.js";
import { readControllerOverride, recordControllerOverride } from "../shared/engrave/workbenchParams.js";
import { isActiveOverlayStatus } from "./engraveSendHelpers.js";

/**
 * 雕刻发送任务轮询跟踪（含 launch_id 原子作废与不确定核实）、状态重置与主动取消子 Hook。
 */
export function useEngraveSendPolling({
  workflowRef,
  connectionFormRef,
  overlayStatusRef,
  sendProgressRef,
  activeWorkflowIdRef,
  activeWorkflowRef,
  pollingCleanupRef,
  lastLoggedPctRef,
  latestRef,
  postJsonRef,
  showConfirmRef,
  showAlertRef,
  startJobPollingRef,
  setOverlayStatus,
  setSendProgress,
  setPollSafetyNotice,
  setActiveWorkflowId,
}) {
  const stopPolling = useCallback(() => {
    pollingCleanupRef.current?.();
    pollingCleanupRef.current = null;
  }, [pollingCleanupRef]);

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
  }, [
    overlayStatusRef,
    pollingCleanupRef,
    activeWorkflowIdRef,
    activeWorkflowRef,
    setOverlayStatus,
    setActiveWorkflowId,
    setSendProgress,
    setPollSafetyNotice,
  ]);

  // 查询失败保留最后已知任务状态，绝不撤掉停止与急停控制；
  // 携带 launchId 时严格以后端登记与原子作废为准：只有后端确认已作废/未启动才解锁，绝不靠计时猜测（r147）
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
      const restoreOrClearOnSettle = () => {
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
            if (pollingCleanupRef.current === stop) pollingCleanupRef.current = null;
            restoreOrClearOnSettle();
            const msg = launchIndeterminateMessage(state);
            setPollSafetyNotice(msg);
            latestRef.current.onLog?.("DISPATCH", msg, "warn");
            void showAlertRef.current(msg, { title: "无法确认是否启动 · 请现场核实", tone: "warning" });
            return;
          }
          if (state.launchVoidConfirmed) {
            stop();
            if (pollingCleanupRef.current === stop) pollingCleanupRef.current = null;
            restoreOrClearOnSettle();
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
    [
      connectionFormRef,
      overlayStatusRef,
      sendProgressRef,
      activeWorkflowIdRef,
      activeWorkflowRef,
      pollingCleanupRef,
      lastLoggedPctRef,
      latestRef,
      postJsonRef,
      showAlertRef,
      startJobPollingRef,
      setOverlayStatus,
      setSendProgress,
      setPollSafetyNotice,
      setActiveWorkflowId,
    ],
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
    [activeWorkflowIdRef, workflowRef, showConfirmRef, postJsonRef, latestRef, showAlertRef],
  );

  return {
    stopPolling,
    resetRunState,
    startStatusPolling,
    cancelJob,
  };
}
