import { canResumeJob, sendProgressFromResult } from "../job/estopResumeState.js";

export const EMERGENCY_KINDS = Object.freeze({
  HALT: "halt",
  AIR_OFF: "air-off",
  ALARM: "alarm",
});

const DEFAULT_AIR_OFF_DETAIL = "连接中断，软件不能确认气泵已关。请到机器旁检查并手动关闭。";

/** 去掉后端 target_key 的 network:/serial: 前缀，得到面向用户的地址文本。 */
export function formatTargetAddress(rawTarget) {
  const text = typeof rawTarget === "string" ? rawTarget.trim() : "";
  if (!text) return "";
  return text.replace(/^(?:network|serial):/i, "").trim();
}

/**
 * 组合机器名与地址（多台机器同时出事时必须同时写清机器名和地址，避免认错台）。
 */
export function formatEmergencyMachineLabel(name, rawTarget) {
  const cleanName = typeof name === "string" ? name.trim() : "";
  const addr = formatTargetAddress(rawTarget);
  if (cleanName && addr && cleanName.toLowerCase() !== addr.toLowerCase()) {
    return `${cleanName}（${addr}）`;
  }
  return cleanName || addr || "";
}

/**
 * 清洗面向用户的气泵未关说明：不向界面裸露 G-code 指令 M9，保留其余具体故障说明。
 */
export function sanitizeAirOffHint(rawHint) {
  const text = typeof rawHint === "string" ? rawHint.trim() : "";
  if (!text) return DEFAULT_AIR_OFF_DETAIL;
  if (/软件无法确保已发送\s*M9\s*关闭气泵/.test(text)) {
    return text.replace(/软件无法确保已发送\s*M9\s*关闭气泵/g, "软件不能确认气泵已关");
  }
  return text.replace(/\s*\bM9\b\s*/g, " ").replace(/\s{2,}/g, " ").trim() || DEFAULT_AIR_OFF_DETAIL;
}

/** 仅按控制器真实上报的 pins 推导报警线索；拿不到原因返回空串，绝不编造。 */
export function resolveAlarmReason(liveStatus) {
  const pins = typeof liveStatus?.pins === "string" ? liveStatus.pins.toUpperCase() : "";
  if (pins.includes("E")) return "检测到急停信号";
  if (pins.includes("D")) return "检测到安全门打开";
  if (/[XYZ]/.test(pins)) return "触发限位开关";
  return "";
}

function jobLooksLikeEstop(job, wf, estopCount) {
  if (estopCount > 0) return true;
  const err = String(wf?.send_result?.error || wf?.send_result?.reason || job?.phaseText || "");
  return /急停|0x18|estop/i.test(err);
}

/**
 * 全站唯一紧急提醒判定纯函数（验收清单唯一源）：
 * 收拢三类安全提醒并按紧急度严格排序：
 *   1. 停机结果未确认 / 按过急停等确认停稳（halt；排除已证实为温和取消可续雕的那一条）
 *   2. 请手动关闭气泵（air-off）
 *   3. 机器报警（alarm，liveStatus.state === "Alarm"）
 * 同类按发生先后稳定排序（由调用方传入持久化 `orderTracker` Map 记住首次出现序号），绝不吞掉第二台机器或同类多条。
 */
export function deriveEmergencyAlerts({
  activeJobs = [],
  airAlerts = [],
  connectionStatus = null,
  recentWorks = [],
  dryRunEnabled = false,
  estopCount = 0,
  dismissedStoppedIds = null,
  resolveMachineName = null,
  orderTracker = null,
} = {}) {
  const items = [];
  const worksById = new Map();
  for (const wf of Array.isArray(recentWorks) ? recentWorks : []) {
    if (wf?.workflow_id) worksById.set(wf.workflow_id, wf);
  }

  const isResumableCancelWorkflow = (wf) => {
    if (!wf || String(wf.status || "").toLowerCase() !== "cancelled") return false;
    if (dismissedStoppedIds?.has?.(wf.workflow_id)) return false;
    const progress = sendProgressFromResult(wf.send_result);
    return canResumeJob(progress, "cancelled", dryRunEnabled);
  };

  // 1. 停机结果未确认 / 按过急停等确认停稳（全部保留，不截断多台机器）
  const unknownJobs = Array.isArray(activeJobs) ? activeJobs.filter((j) => j?.stateUnknown && j?.jobId) : [];
  for (const job of unknownJobs) {
    const matchedWf = job.workflowId ? worksById.get(job.workflowId) : null;
    if (isResumableCancelWorkflow(matchedWf)) continue;
    const isEstop = jobLooksLikeEstop(job, matchedWf, estopCount);
    const target = formatTargetAddress(job.target);
    const machineName = resolveMachineName?.(job.target || target) || "";
    items.push({
      id: `halt:${job.jobId}`,
      kind: EMERGENCY_KINDS.HALT,
      priority: 1,
      jobId: job.jobId,
      workflowId: job.workflowId || "",
      target,
      machineName,
      machineLabel: formatEmergencyMachineLabel(machineName, target),
      title: isEstop ? "已经按了急停" : "停机结果未确认",
      detail: "连接可能中断，机器可能仍在运行。请到机器旁确认激光已灭、激光头停稳（必要时按实体急停），再点「已经停稳」。",
      canConfirm: job.canAcknowledgeStop !== false,
      actionLabel: "已经停稳",
      readonlyHint: "请在电脑端确认",
      job,
    });
  }

  // 2. 请手动关闭气泵（全部保留，不截断多台机器）
  const airList = Array.isArray(airAlerts) ? airAlerts.filter((a) => a && a.jobId) : [];
  for (const alert of airList) {
    const target = formatTargetAddress(alert.target);
    const machineName = resolveMachineName?.(alert.target || target) || "";
    items.push({
      id: `air-off:${alert.jobId}`,
      kind: EMERGENCY_KINDS.AIR_OFF,
      priority: 2,
      jobId: alert.jobId,
      target,
      machineName,
      machineLabel: formatEmergencyMachineLabel(machineName, target),
      title: "请手动关闭气泵",
      detail: sanitizeAirOffHint(alert.hint),
      canConfirm: alert.canAcknowledge !== false,
      actionLabel: "我已关闭气泵",
      readonlyHint: "请在电脑端确认",
      alert,
    });
  }

  // 3. 机器报警（拿不到原因只说“雕刻机报警了”，不编造）
  if (connectionStatus?.connected === true && connectionStatus?.liveStatus?.state === "Alarm") {
    const rawTarget = connectionStatus.liveStatus?.target_key || connectionStatus.targetKey || "";
    const target = formatTargetAddress(rawTarget);
    const machineName = resolveMachineName?.(rawTarget || target) || "";
    const reason = resolveAlarmReason(connectionStatus.liveStatus);
    items.push({
      id: `alarm:${target || "current"}`,
      kind: EMERGENCY_KINDS.ALARM,
      priority: 3,
      target,
      machineName,
      machineLabel: formatEmergencyMachineLabel(machineName, target),
      title: reason ? `雕刻机报警了：${reason}` : "雕刻机报警了",
      detail: "先看看激光头有没有卡住东西，再解除。解除后位置会丢，要重新对准。",
      canConfirm: true,
      actionLabel: "解除报警",
      readonlyHint: "请在电脑端确认",
    });
  }

  if (orderTracker instanceof Map) {
    const activeIds = new Set(items.map((item) => item.id));
    for (const key of orderTracker.keys()) {
      if (!activeIds.has(key)) orderTracker.delete(key);
    }
    let nextSeq = 0;
    for (const seq of orderTracker.values()) {
      if (seq > nextSeq) nextSeq = seq;
    }
    for (const item of items) {
      if (!orderTracker.has(item.id)) {
        nextSeq += 1;
        orderTracker.set(item.id, nextSeq);
      }
    }
    items.sort((a, b) => (
      a.priority - b.priority
      || (orderTracker.get(a.id) ?? 0) - (orderTracker.get(b.id) ?? 0)
      || a.id.localeCompare(b.id)
    ));
  } else {
    items.sort((a, b) => a.priority - b.priority || a.id.localeCompare(b.id));
  }

  return items;
}
