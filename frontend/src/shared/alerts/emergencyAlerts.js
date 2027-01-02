export const EMERGENCY_KINDS = Object.freeze({
  HALT: "halt",
  AIR_OFF: "air-off",
  ALARM: "alarm",
});

const DEFAULT_AIR_OFF_DETAIL = "连接中断，软件不能确认气泵已关。请到机器旁检查并手动关闭。";

/** 恢复出来的未确认记录，接在原红条说明后面。startedAt 为 Unix 秒。 */
export function recoveredStopNote(startedAt) {
  const n = Number(startedAt);
  if (!Number.isFinite(n) || n <= 0) return "上次关闭前未确认。";
  const d = new Date(n * 1000);
  const p = (v) => String(v).padStart(2, "0");
  return `上次关闭前未确认，开始于 ${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}。`;
}

function withRecovered(detail, source) {
  return source?.recovered === true ? `${detail}${recoveredStopNote(source.startedAt)}` : detail;
}

/** 合并后的恢复说明：停机或气泵任一是恢复出来的，就接上那一句。 */
function recoveredSource(job, air) {
  if (job?.recovered === true) return job;
  if (air?.recovered === true) return air;
  return job;
}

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

/**
 * 读屏播报与换条防连点的语义去重键：
 * 包含「条目 ID + 安全类别 + 是否含气泵危险 + 显示地址」——
 * - 同任务新增气泵危险（plain -> air）时变化，触发读屏重播与 650ms 防连点；
 * - 仅补齐异步机器名、计数变化或轮询重复时不变化，避免反复打扰。
 */
export function emergencyAnnouncementKey(item) {
  if (!item?.id) return "";
  const hazard = item.includesAirOff ? "air" : "plain";
  const addr = formatTargetAddress(item.target || item.job?.target || item.alert?.target || "");
  return `${item.id}|${item.kind || ""}|${hazard}|${addr}`;
}

/**
 * 全站唯一紧急提醒判定纯函数（验收清单唯一源）：
 * 收拢三类安全提醒并按紧急度严格排序：
 *   1. 停机结果未确认 / 按过急停等确认停稳（halt：凡后端报告 stateUnknown 一律保留；同 jobId 的气泵提醒一并合为单条）
 *   2. 请手动关闭气泵（air-off：其余未与同 jobId 停机未确认合并的气泵提醒）
 *   3. 机器报警（alarm，liveStatus.state === "Alarm"）
 * 同类按发生先后稳定排序（由调用方传入持久化 `orderTracker` Map 记住首次出现序号），绝不吞掉第二台机器或同类多条。
 */
export function deriveEmergencyAlerts({
  activeJobs = [],
  airAlerts = [],
  connectionStatus = null,
  estopCount = 0,
  resolveMachineName = null,
  orderTracker = null,
} = {}) {
  const items = [];
  const unknownJobs = Array.isArray(activeJobs) ? activeJobs.filter((j) => j?.stateUnknown && j?.jobId) : [];
  const airList = Array.isArray(airAlerts) ? airAlerts.filter((a) => a && a.jobId) : [];
  const haltCount = new Map();
  for (const job of unknownJobs) haltCount.set(job.jobId, (haltCount.get(job.jobId) || 0) + 1);
  const airCount = new Map();
  for (const alert of airList) airCount.set(alert.jobId, (airCount.get(alert.jobId) || 0) + 1);
  const haltId = (job) => (haltCount.get(job.jobId) > 1 ? `halt:${job.confirmToken || job.target || job.jobId}` : `halt:${job.jobId}`);
  const airId = (alert) => (airCount.get(alert.jobId) > 1 ? `air-off:${alert.confirmToken || alert.target || alert.jobId}` : `air-off:${alert.jobId}`);
  const usedAir = new Set();

  // 1. 停机结果未确认 / 按过急停等确认停稳（后端不区分取消是否可续雕，凡 stateUnknown 一律要求确认；同 jobId 气泵合一）
  for (const job of unknownJobs) {
    const isEstop = estopCount > 0;
    const candidates = [];
    airList.forEach((alert, index) => {
      if (usedAir.has(index) || alert.jobId !== job.jobId) return;
      candidates.push({ alert, index });
    });
    const token = job.confirmToken || "";
    const equal = token
      ? candidates.find((item) => item.alert.confirmToken && item.alert.confirmToken === token) || null
      : null;
    const haltCountForJob = haltCount.get(job.jobId) || 0;
    const missingToken = !token || candidates.some((item) => !item.alert.confirmToken);
    let paired = equal;
    let markAll = false;
    if (!equal && missingToken) {
      // 旧数据任一边没有凭证：沿用原来的配对。多条停机且自己有凭证时只认相等的；否则认最后一条。单条停机把同编号气泵都标成已用。
      if (haltCountForJob > 1 && token) paired = candidates.find((item) => item.alert.confirmToken === token) || null;
      else if (candidates.length) {
        paired = candidates[candidates.length - 1];
        markAll = haltCountForJob <= 1;
      }
    } else if (!equal && haltCountForJob <= 1 && candidates.length === 1) {
      // 两边都有凭证但不相等，且这一编号只有一条停机、一条气泵：仍合并。地址写法不同的同机旧记录靠这个留在一条里。
      paired = candidates[0];
    }
    const pairedAir = paired?.alert || null;
    if (paired) {
      if (markAll) candidates.forEach((item) => usedAir.add(item.index));
      else usedAir.add(paired.index);
    }
    const rawTarget = job.target || pairedAir?.target || "";
    const target = formatTargetAddress(rawTarget);
    const machineName = resolveMachineName?.(rawTarget || target) || "";
    if (pairedAir) {
      items.push({
        id: haltId(job),
        kind: EMERGENCY_KINDS.HALT,
        priority: 1,
        jobId: job.jobId,
        target,
        machineName,
        machineLabel: formatEmergencyMachineLabel(machineName, target),
        title: isEstop ? "已经按了急停，且请手动关闭气泵" : "停机结果未确认，且请手动关闭气泵",
        detail: withRecovered("连接可能中断，机器可能仍在运行，且软件不能确认气泵已关。请到机器旁检查确认：激光已熄灭、激光头已停稳、气泵已手动关闭（必要时按实体急停），再点「已确认停稳并关气泵」。", recoveredSource(job, pairedAir)),
        canConfirm: job.canAcknowledgeStop !== false && pairedAir.canAcknowledge !== false,
        actionLabel: "已确认停稳并关气泵",
        readonlyHint: "请在电脑端确认",
        includesAirOff: true,
        clearsAir: job.clearsAir,
        job,
        airAlert: pairedAir,
      });
    } else {
      items.push({
        id: haltId(job),
        kind: EMERGENCY_KINDS.HALT,
        priority: 1,
        jobId: job.jobId,
        target,
        machineName,
        machineLabel: formatEmergencyMachineLabel(machineName, target),
        title: isEstop ? "已经按了急停" : "停机结果未确认",
        detail: withRecovered("连接可能中断，机器可能仍在运行。请到机器旁确认激光已熄灭、激光头已停稳（必要时按实体急停），再点「已确认停稳」。", recoveredSource(job, null)),
        canConfirm: job.canAcknowledgeStop !== false,
        actionLabel: "已确认停稳",
        readonlyHint: "请在电脑端确认",
        includesAirOff: false,
        clearsAir: job.clearsAir,
        job,
      });
    }
  }

  // 2. 请手动关闭气泵（未与同 jobId 停机未确认合一的其余条目，全部保留，不截断多台机器）
  airList.forEach((alert, index) => {
    if (usedAir.has(index)) return;
    const target = formatTargetAddress(alert.target);
    const machineName = resolveMachineName?.(alert.target || target) || "";
    items.push({
      id: airId(alert),
      kind: EMERGENCY_KINDS.AIR_OFF,
      clearsStop: alert.clearsStop,
      priority: 2,
      jobId: alert.jobId,
      target,
      machineName,
      machineLabel: formatEmergencyMachineLabel(machineName, target),
      title: "请手动关闭气泵",
      detail: withRecovered(sanitizeAirOffHint(alert.hint), alert),
      canConfirm: alert.canAcknowledge !== false,
      actionLabel: "我已关闭气泵",
      readonlyHint: "请在电脑端确认",
      alert,
    });
  });

  // 3. 机器报警（拿不到原因只说“雕刻机报警了”，不编造）
  if (connectionStatus?.connected === true && connectionStatus?.liveStatus?.state === "Alarm") {
    const rawTarget = connectionStatus.liveStatus?.target_key || connectionStatus.targetKey || "";
    const target = formatTargetAddress(rawTarget);
    const machineName = resolveMachineName?.(rawTarget || target) || "";
    const reason = resolveAlarmReason(connectionStatus.liveStatus);
    items.push({
      id: `alarm:${target || "current"}`,
      kind: EMERGENCY_KINDS.ALARM,
      unlockToken: connectionStatus.liveStatus.unlock_token,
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

/** 显示后端给出的本次清除范围。 */
export function resolveEmergencyConfirmSpec(item) {
  const target = item?.target || item?.job?.target || item?.alert?.target || "";
  const machineText = item?.machineLabel || formatEmergencyMachineLabel(item?.machineName, target);
  const items = machineText ? [{ label: "目标机器", value: machineText }] : null;

  if (item.kind === EMERGENCY_KINDS.HALT || item.clearsStop) {
    if ((item.clearsAir && item.includesAirOff) || item.kind === EMERGENCY_KINDS.AIR_OFF) {
      return {
        title: "确认已停稳并关闭气泵？",
        message: "请确认已经在机器旁逐项检查完成：激光已熄灭、激光头已完全停稳、气泵已手动关闭。本次确认将同时清除该任务的停机未确认与手动关气泵提醒。",
        confirmText: "已确认停稳并关气泵",
        defaultFocus: "cancel",
        items,
      };
    }
    if (item.clearsAir) {
      return {
        title: "确认设备已停稳并关闭气泵？",
        message: "请确认已经在机器旁逐项检查完成：激光已熄灭、激光头已完全停稳，且同一台机器的气泵已手动关闭（确认停稳后会一并清除该机器的气泵提醒）。",
        confirmText: "已确认停稳",
        defaultFocus: "cancel",
        items,
      };
    }
    return {
      title: "确认设备已停稳？",
      message: "请确认已经在机器旁检查过：激光已熄灭、激光头已完全停稳，再移除停机提醒。",
      confirmText: "已确认停稳",
      defaultFocus: "cancel",
      items,
    };
  }

  return {
    title: "确认已关闭气泵？",
    message: "请确认已经在机器旁手动关掉了气泵。",
    confirmText: "我已关闭气泵",
    defaultFocus: "cancel",
    items,
  };
}
