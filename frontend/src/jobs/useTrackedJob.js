import { useCallback, useEffect, useRef, useState } from "react";
import { postJson } from "../api/client.js";
import { showAlert, showEstopResult } from "../appDialog.js";
import {
  applyJobPoll,
  launchIndeterminateMessage,
  launchNotStartedMessage,
  markStopRequested,
  pollLaunchStatusAndVoid,
  startJobPolling,
} from "../approvalJobMonitor.js";
import { currentEstopRun, onEmergencyStop } from "../estopBus.js";
import { claimEstopContext, estopResultTargets, jobEstopContext, stopPageTarget } from "../globalEstop.js";
import { registerLaunchedDesign } from "../repeatSendGuard.js";
import { TERMINAL_STATUSES } from "../state/statusNormalize.js";
import { sendEstopRequest, trackEstop } from "../usePageEstop.js";

/**
 * 审批与 AI 预览共用的发送进度跟踪 + 急停监听 hook（shell.md 3.9）。
 * 必须挂在不会随弹层收起而卸载的层级（如 App 级或常驻 Center 组件）。
 * 查询失败不等于任务失败；轮询互不重叠，旧请求不能覆盖新任务。
 */
export function useTrackedJob({
  onNotStarted = null,
  onIndeterminate = null,
  postJsonFn = postJson,
  sendEstopFn = sendEstopRequest,
  trackEstopFn = trackEstop,
  showAlertFn = showAlert,
  showEstopResultFn = showEstopResult,
  startPollingFn = startJobPolling,
  eventTarget = undefined,
} = {}) {
  const [job, setJob] = useState(null);
  const jobRef = useRef(null);
  jobRef.current = job;

  const depsRef = useRef(null);
  depsRef.current = {
    onNotStarted,
    onIndeterminate,
    postJsonFn,
    sendEstopFn,
    trackEstopFn,
    showAlertFn,
    showEstopResultFn,
    startPollingFn,
  };

  const jobId = job?.id;
  const jobKind = job?.kind;
  const jobStatus = job?.status;
  const jobLaunchId = job?.launchId || "";

  useEffect(() => {
    if (!jobId || TERMINAL_STATUSES.has(jobStatus)) return undefined;
    const [id, kind, launchId] = [jobId, jobKind, jobLaunchId];
    return depsRef.current.startPollingFn(
      (signal) =>
        pollLaunchStatusAndVoid({
          launchId,
          allowVoid: Boolean(jobRef.current?.awaitingLaunch && !jobRef.current?.launchConfirmedStarted),
          signal,
          fetchStatus: (sig) =>
            kind === "calibration"
              ? depsRef.current.postJsonFn(
                  "/api/material-lab/status",
                  { calibration_id: id, ...(launchId ? { launch_id: launchId } : {}) },
                  { signal: sig },
                )
              : depsRef.current.postJsonFn(
                  "/api/workflow",
                  { action: "status", workflow_id: id, ...(launchId ? { launch_id: launchId } : {}) },
                  { signal: sig },
                ),
          voidLaunch: (lid, sig) =>
            depsRef.current.postJsonFn(
              "/api/launches/void",
              { launch_id: lid, record_id: id },
              { signal: sig },
            ),
        }),
      (res) => {
        const current = jobRef.current;
        const next = applyJobPoll(current, id, kind, res);
        if (next?.launchConfirmedStarted || next?.launchIndeterminate) {
          registerLaunchedDesign(next.design, res?.data?.result);
        }
        if (next && next.launchIndeterminate) {
          jobRef.current = null;
          setJob(null);
          depsRef.current.onIndeterminate?.(next);
          const msg = launchIndeterminateMessage(next);
          void depsRef.current.showAlertFn(msg, {
            title: "无法确认是否启动 · 请现场核实",
            tone: "warning",
          });
          return;
        }
        if (next && next.launchVoidConfirmed) {
          jobRef.current = null;
          setJob(null);
          depsRef.current.onNotStarted?.(next);
          const msg = launchNotStartedMessage(next);
          void depsRef.current.showAlertFn(msg, {
            title: next.launchState === "rejected" ? "发送未启动" : "没有发出去 · 可以重试",
            tone: "warning",
          });
          return;
        }
        jobRef.current = next;
        setJob(next);
      },
    );
  }, [jobId, jobKind, jobStatus, jobLaunchId]);

  const emergencyStop = useCallback(async () => {
    const current = jobRef.current;
    if (!current?.id) return;
    const id = current.id;
    const run = currentEstopRun();
    const context = jobEstopContext(id, current.target);
    const target = estopResultTargets(context);
    const { kind, message: text } = await depsRef.current.trackEstopFn(() =>
      stopPageTarget(depsRef.current.sendEstopFn, context),
    );
    if (kind === "sent") {
      setJob((cur) => markStopRequested(cur, id));
      void depsRef.current.showEstopResultFn(
        `${text || "0x18 已发送"}。0x18 不代替控制器上的硬件急停按钮，请确认设备已停止。`,
        {
          run,
          title: "已发送急停 0x18",
          tone: "warning",
          target,
        },
      );
    } else {
      void depsRef.current.showEstopResultFn(
        `${text || "急停发送失败"}。如设备仍在运动或出光，请立即按控制器上的硬件急停。`,
        {
          run,
          title: "急停未确认",
          tone: "error",
          target,
        },
      );
    }
  }, []);

  const cancel = useCallback(async () => {
    const current = jobRef.current;
    if (!current?.id) return;
    if (current.kind !== "workflow") {
      await emergencyStop();
      return;
    }
    const id = current.id;
    const res = await depsRef.current.postJsonFn("/api/workflow", { action: "cancel", workflow_id: id });
    if (res.ok && res.data?.success) {
      setJob((cur) => markStopRequested(cur, id));
    } else {
      void depsRef.current.showAlertFn(
        typeof res.data?.result === "string" ? res.data.result : "取消请求失败",
        { title: "取消未完成", tone: "error" },
      );
    }
  }, [emergencyStop]);

  // 顶栏急停在执行覆盖层期间也有效；按 job:<id> 登记，不拦截不同设备目标的页面急停
  useEffect(
    () =>
      onEmergencyStop(
        (detail) => {
          const current = jobRef.current;
          if (!current?.id || current.status === "completed") return false;
          if (claimEstopContext(detail, jobEstopContext(current.id, current.target))) {
            void emergencyStop();
          }
          return false;
        },
        eventTarget ?? globalThis.window,
        { byTarget: true },
      ),
    [emergencyStop, eventTarget],
  );

  /** `nextJob.design` 是点开刻时冻结的图案（`freezeLaunchedDesign`），确认开始刻过就登记。 */
  const start = useCallback((nextJob) => {
    if (nextJob?.launchConfirmedStarted) registerLaunchedDesign(nextJob.design);
    jobRef.current = nextJob;
    setJob(nextJob);
  }, []);

  const clear = useCallback(() => {
    jobRef.current = null;
    setJob(null);
  }, []);

  return {
    job,
    jobRef,
    start,
    cancel,
    emergencyStop,
    clear,
  };
}
