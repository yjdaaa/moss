import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { postJson } from "../api/client.js";
import { showAlert } from "../ui/appDialog.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../shared/job/approvalState.js";
import {
  LIVE_OVERRIDE_ACTIONS,
  liveOverrideRequest,
  resolveLiveOverrideTarget,
} from "../shared/device/registrationState.js";
import {
  isControllerOverrideModified,
  parseControllerOverride,
  readControllerOverride,
  recordControllerOverride,
} from "../shared/engrave/workbenchParams.js";

/**
 * 加工中实时功率与速度倍率微调 Hook（r73）：
 * - 实时倍率指令只走正在运行任务的原通道（`resolveLiveOverrideTarget`），绝不随连接表单改动发往别的机器；
 * - 同步从 `activeJobs` 和 `sendProgress` 的状态报告提取 `Ov:` 倍率写入缓存，供下一次开刻确认框提示。
 */
export function useLiveOverride({
  sendProgress = null,
  activeJobs = [],
  currentWorkflow = null,
  connectionTarget = null,
  overlayStatus = "pending",
  explicitTarget = undefined,
  onLog = null,
  postJsonFn = postJson,
  showAlertFn = showAlert,
} = {}) {
  const [busyAction, setBusyAction] = useState("");
  const [error, setError] = useState("");

  const connMode = connectionTarget?.connection_mode || "";
  const connPort = connectionTarget?.port ?? "";
  const connBaudrate = String(connectionTarget?.baudrate ?? "115200");
  const connHost = connectionTarget?.network_host ?? "";
  const connTelnetPort = String(connectionTarget?.network_telnet_port ?? "23");

  const stableConnTarget = useMemo(
    () =>
      connMode
        ? {
            connection_mode: connMode,
            port: connPort,
            baudrate: connBaudrate,
            network_host: connHost,
            network_telnet_port: connTelnetPort,
          }
        : null,
    [connMode, connPort, connBaudrate, connHost, connTelnetPort],
  );

  const [controllerOverride, setControllerOverride] = useState(() =>
    stableConnTarget ? readControllerOverride(stableConnTarget) : null,
  );

  useEffect(() => {
    if (!stableConnTarget) return;
    setControllerOverride(readControllerOverride(stableConnTarget));
  }, [stableConnTarget]);

  useEffect(() => {
    if (!Array.isArray(activeJobs) || activeJobs.length === 0) return;
    let updated = false;
    for (const job of activeJobs) {
      if (job?.last_status_report && recordControllerOverride(job.target || stableConnTarget, job.last_status_report)) {
        updated = true;
      }
    }
    if (updated && stableConnTarget) {
      setControllerOverride(readControllerOverride(stableConnTarget));
    }
  }, [activeJobs, stableConnTarget]);

  const target = useMemo(
    () =>
      explicitTarget !== undefined
        ? explicitTarget
        : resolveLiveOverrideTarget({ sendProgress, activeJobs, currentWorkflow }),
    [explicitTarget, sendProgress, activeJobs, currentWorkflow],
  );

  const canOverride =
    (overlayStatus === "running" || overlayStatus === "sending")
    && sendProgress?.mode !== "sd_offline"
    && Boolean(target);

  const runningJobReport = useMemo(() => {
    if (!Array.isArray(activeJobs)) return "";
    const hit = activeJobs.find(
      (job) =>
        job
        && job.state === "running"
        && (!currentWorkflow?.workflow_id
          || job.workflow_id === currentWorkflow.workflow_id
          || job.job_id === currentWorkflow.workflow_id),
    );
    return hit?.last_status_report || "";
  }, [activeJobs, currentWorkflow?.workflow_id]);

  const liveOverrideState =
    parseControllerOverride(sendProgress?.last_status_report)
    || parseControllerOverride(runningJobReport)
    || parseControllerOverride(controllerOverride);
  const overrideModified = isControllerOverrideModified(liveOverrideState);

  const busyActionRef = useRef(busyAction);
  const targetRef = useRef(target);
  const onLogRef = useRef(onLog);
  const postJsonRef = useRef(postJsonFn);
  const showAlertRef = useRef(showAlertFn);
  busyActionRef.current = busyAction;
  targetRef.current = target;
  onLogRef.current = onLog;
  postJsonRef.current = postJsonFn;
  showAlertRef.current = showAlertFn;

  const sendOverride = useCallback(async (action) => {
    if (busyActionRef.current) return false;
    const liveTarget = targetRef.current;
    if (!liveTarget) return false;
    const payload = liveOverrideRequest(liveTarget, action);
    if (!payload) return false;
    const label = LIVE_OVERRIDE_ACTIONS[action] || action;
    busyActionRef.current = action;
    setBusyAction(action);
    setError("");
    try {
      const res = await postJsonRef.current("/api/safe-action", payload);
      if (isApprovalRequiredResponse(res)) {
        const msg = approvalPendingMessage(res, label);
        onLogRef.current?.("SAFE", msg, "warn");
        await showAlertRef.current(msg, { title: "等待桌面审批", tone: "info" });
        return false;
      }
      if (res?.ok && res.data?.success) {
        onLogRef.current?.("SAFE", res.data.result || `${label}已实时发送`, "ok");
        return true;
      }
      const reason = res?.data?.result || `${label}发送失败`;
      setError(reason);
      onLogRef.current?.("SAFE", reason, "error");
      return false;
    } catch (err) {
      const reason = `${label}请求异常：${err instanceof Error ? err.message : String(err)}`;
      setError(reason);
      onLogRef.current?.("SAFE", reason, "error");
      return false;
    } finally {
      busyActionRef.current = "";
      setBusyAction("");
    }
  }, []);

  return {
    canOverride,
    target,
    controllerOverride,
    setControllerOverride,
    liveOverrideState,
    overrideModified,
    busyAction,
    error,
    sendOverride,
  };
}
