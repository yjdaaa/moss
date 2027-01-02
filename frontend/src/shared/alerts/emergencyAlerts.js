export const EMERGENCY_KINDS = Object.freeze({
  HALT: "halt",
  AIR_OFF: "air-off",
  ALARM: "alarm",
});

const DEFAULT_AIR_OFF_DETAIL = "连接中断，软件不能确认气泵已关。请到机器旁检查并手动关闭。";

function isWindowsComPort(raw) {
  return raw.length >= 4 && /^com\d+$/i.test(raw);
}

function normalizeSerialPortName(port) {
  const trimmed = String(port ?? "").trim();
  const stripped = trimmed.startsWith("\\\\.\\") ? trimmed.slice(4) : trimmed;
  if (isWindowsComPort(stripped)) return `COM${stripped.slice(3)}`;
  return trimmed;
}

function parseTcpHostPort(raw) {
  const body = String(raw ?? "").trim().replace(/\/+$/, "");
  if (!body || /\s/.test(body)) return null;
  if (body.startsWith("[")) {
    const closeIdx = body.indexOf("]");
    if (closeIdx <= 1) return null;
    const host = body.slice(1, closeIdx);
    const after = body.slice(closeIdx + 1);
    if (!after) return { host: host.toLowerCase(), port: 23 };
    if (!after.startsWith(":")) return null;
    const portStr = after.slice(1);
    if (!/^\d+$/.test(portStr)) return null;
    const port = Number(portStr);
    if (!Number.isInteger(port) || port <= 0 || port > 65535) return null;
    return { host: host.toLowerCase(), port };
  }
  const lastColon = body.lastIndexOf(":");
  if (lastColon > 0) {
    const host = body.slice(0, lastColon);
    const portStr = body.slice(lastColon + 1);
    if (!host || host.includes(":") || host.includes("/") || !/^\d+$/.test(portStr)) return null;
    const port = Number(portStr);
    if (!Number.isInteger(port) || port <= 0 || port > 65535) return null;
    return { host: host.toLowerCase(), port };
  }
  if (body.includes("/")) return null;
  return { host: body.toLowerCase(), port: 23 };
}

function parseBaudRate(raw) {
  const trimmed = String(raw ?? "").trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const baud = Number(trimmed);
  return Number.isInteger(baud) && baud >= 1200 && baud <= 4_000_000 ? baud : null;
}

/**
 * 与后端 `crates/laser-device/src/transport.rs::canonicalize_target_key` 对齐的目标规范键：
 * 统一处理 `network:` / `tcp://` / `serial:` / `serial://` 前缀、主机与 IPv6 大小写、缺省端口 23、
 * Windows `COMn`（含 `\\.\` 前缀与大小写）及串口波特率。
 */
export function canonicalizeTargetKey(raw) {
  const trimmed = String(raw ?? "").trim();
  if (!trimmed) return "";
  const lower = trimmed.toLowerCase();

  if (lower.startsWith("tcp://") || lower.startsWith("network:")) {
    const rest = lower.startsWith("tcp://") ? trimmed.slice(6) : trimmed.slice(8);
    const parsed = parseTcpHostPort(rest);
    if (!parsed) return lower;
    return parsed.host.includes(":") ? `[${parsed.host}]:${parsed.port}` : `${parsed.host}:${parsed.port}`;
  }
  if (lower.startsWith("serial://") || lower.startsWith("serial:")) {
    const rest = (lower.startsWith("serial://") ? trimmed.slice(9) : trimmed.slice(7)).trim();
    if (!rest) return lower;
    const sepIdx = rest.lastIndexOf("@") >= 0 ? rest.lastIndexOf("@") : rest.lastIndexOf(":");
    if (sepIdx > 0) {
      const baud = parseBaudRate(rest.slice(sepIdx + 1));
      const port = normalizeSerialPortName(rest.slice(0, sepIdx));
      if (baud !== null && port) return `${port}@${baud}`;
    }
    return normalizeSerialPortName(rest);
  }
  if (lower.includes("://")) return lower;

  const atIdx = trimmed.lastIndexOf("@");
  if (atIdx > 0) {
    const baud = parseBaudRate(trimmed.slice(atIdx + 1));
    const port = normalizeSerialPortName(trimmed.slice(0, atIdx));
    if (baud !== null && port) return `${port}@${baud}`;
  }
  const strippedWin = trimmed.startsWith("\\\\.\\") ? trimmed.slice(4) : trimmed;
  if (isWindowsComPort(strippedWin) || trimmed.startsWith("/")) {
    return normalizeSerialPortName(trimmed);
  }
  const tcp = parseTcpHostPort(trimmed);
  if (tcp) {
    return tcp.host.includes(":") ? `[${tcp.host}]:${tcp.port}` : `${tcp.host}:${tcp.port}`;
  }
  return lower;
}

/** 与后端 `targets_match_canonical` 对齐：两侧均非空且规范键相等才算同一台机器。 */
export function targetsMatchCanonical(a, b) {
  const ka = canonicalizeTargetKey(a);
  const kb = canonicalizeTargetKey(b);
  return Boolean(ka && kb && ka === kb);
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
 * 包含「条目 ID + 安全类别 + 是否含气泵危险 + 规范地址」——
 * - 同任务新增气泵危险（plain -> air）时变化，触发读屏重播与 650ms 防连点；
 * - 仅补齐异步机器名、计数变化或轮询重复时不变化，避免反复打扰。
 */
export function emergencyAnnouncementKey(item) {
  if (!item?.id) return "";
  const hazard = item.includesAirOff ? "air" : "plain";
  const addr = canonicalizeTargetKey(item.target || item.job?.target || item.alert?.target || "");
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
  const airByJobId = new Map();
  for (const alert of airList) airByJobId.set(alert.jobId, alert);
  const mergedAirJobIds = new Set();

  // 1. 停机结果未确认 / 按过急停等确认停稳（后端不区分取消是否可续雕，凡 stateUnknown 一律要求确认；同 jobId 气泵合一）
  for (const job of unknownJobs) {
    const isEstop = estopCount > 0;
    const pairedAir = airByJobId.get(job.jobId) || null;
    if (pairedAir) mergedAirJobIds.add(pairedAir.jobId);
    const rawTarget = job.target || pairedAir?.target || "";
    const target = formatTargetAddress(rawTarget);
    const machineName = resolveMachineName?.(rawTarget || target) || "";
    const sameMachineAir = Boolean(pairedAir)
      || airList.some((a) => a.jobId !== job.jobId && targetsMatchCanonical(rawTarget, a.target));

    if (pairedAir) {
      items.push({
        id: `halt:${job.jobId}`,
        kind: EMERGENCY_KINDS.HALT,
        priority: 1,
        jobId: job.jobId,
        target,
        machineName,
        machineLabel: formatEmergencyMachineLabel(machineName, target),
        title: isEstop ? "已经按了急停，且请手动关闭气泵" : "停机结果未确认，且请手动关闭气泵",
        detail: "连接可能中断，机器可能仍在运行，且软件不能确认气泵已关。请到机器旁检查确认：激光已熄灭、激光头已停稳、气泵已手动关闭（必要时按实体急停），再点「已确认停稳并关气泵」。",
        canConfirm: job.canAcknowledgeStop !== false && pairedAir.canAcknowledge !== false,
        actionLabel: "已确认停稳并关气泵",
        readonlyHint: "请在电脑端确认",
        includesAirOff: true,
        alsoClearsAirOnConfirm: true,
        job,
        airAlert: pairedAir,
      });
    } else {
      items.push({
        id: `halt:${job.jobId}`,
        kind: EMERGENCY_KINDS.HALT,
        priority: 1,
        jobId: job.jobId,
        target,
        machineName,
        machineLabel: formatEmergencyMachineLabel(machineName, target),
        title: isEstop ? "已经按了急停" : "停机结果未确认",
        detail: "连接可能中断，机器可能仍在运行。请到机器旁确认激光已熄灭、激光头已停稳（必要时按实体急停），再点「已确认停稳」。",
        canConfirm: job.canAcknowledgeStop !== false,
        actionLabel: "已确认停稳",
        readonlyHint: "请在电脑端确认",
        includesAirOff: false,
        alsoClearsAirOnConfirm: sameMachineAir,
        job,
      });
    }
  }

  // 2. 请手动关闭气泵（未与同 jobId 停机未确认合一的其余条目，全部保留，不截断多台机器）
  for (const alert of airList) {
    if (mergedAirJobIds.has(alert.jobId)) continue;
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

/**
 * 统一生成停机未确认 / 手动关气泵二次确认框规格（含目标机器清单与默认聚焦「取消」），
 * 严格对齐后端 `handle_jobs_acknowledge_stop` 清除语义：
 * 1. 同 jobId 停机未确认 + 气泵未关合一：逐项写全激光已熄灭、激光头已完全停稳、气泵已手动关闭；
 * 2. 不同 jobId、同一台机器（`targetsMatchCanonical`）：确认停稳会一并清掉同机气泵，确认框写明含气泵；
 *    反过来只确认气泵不会删异编号停稳，确认框只问气泵；
 * 3. 不同机器互不影响，各自只问本项。
 */
export function resolveEmergencyConfirmSpec(item, { activeJobs: _activeJobs = [], airAlerts = [] } = {}) {
  const airs = Array.isArray(airAlerts) ? airAlerts : [];
  const kind = item?.kind;
  const jobId = item?.jobId || "";
  const target = item?.target || item?.job?.target || item?.alert?.target || "";
  const machineText = item?.machineLabel || formatEmergencyMachineLabel(item?.machineName, target);
  const items = machineText ? [{ label: "目标机器", value: machineText }] : null;

  if (kind === EMERGENCY_KINDS.HALT) {
    const sameJobAir = Boolean(item?.includesAirOff) || airs.some((a) => a?.jobId === jobId);
    if (sameJobAir) {
      return {
        title: "确认已停稳并关闭气泵？",
        message: "请确认已经在机器旁逐项检查完成：激光已熄灭、激光头已完全停稳、气泵已手动关闭。本次确认将同时清除该任务的停机未确认与手动关气泵提醒。",
        confirmText: "已确认停稳并关气泵",
        defaultFocus: "cancel",
        items,
      };
    }
    const sameMachineAir = Boolean(item?.alsoClearsAirOnConfirm)
      || airs.some((a) => a?.jobId && a.jobId !== jobId && targetsMatchCanonical(target, a.target));
    if (sameMachineAir) {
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

/**
 * 确认框关闭且用户点击“确认”后，用最新轮询状态复核「本次提交会清掉的内容」是否仍与弹框时一致：
 * 必须仍存在对应的未确认条目、目标一致、仍允许确认，且重新计算出的确认规格（title/message/confirmText）完全相同。
 * 任一条件变化即拒绝提交并提示用户重新核对，绝不拿旧确认去清掉新增的危险提醒。
 */
export function validateEmergencyConfirmStillValid(item, initialSpec, { activeJobs = [], airAlerts = [] } = {}) {
  const STALE = { valid: false, error: "状态刚变了，请重新核对" };
  if (!item?.jobId || !initialSpec) return STALE;
  const jobs = Array.isArray(activeJobs) ? activeJobs : [];
  const airs = Array.isArray(airAlerts) ? airAlerts : [];
  const origTarget = item.target || item.job?.target || item.alert?.target || "";

  if (item.kind === EMERGENCY_KINDS.HALT) {
    const liveJob = jobs.find((j) => j?.stateUnknown && j.jobId === item.jobId);
    if (!liveJob || liveJob.canAcknowledgeStop === false) return STALE;
    const liveTarget = liveJob.target || "";
    if ((origTarget || liveTarget) && !targetsMatchCanonical(origTarget, liveTarget)) return STALE;
    const liveSameJobAir = airs.find((a) => a?.jobId === item.jobId) || null;
    if (liveSameJobAir && liveSameJobAir.canAcknowledge === false) return STALE;
    const latestSpec = resolveEmergencyConfirmSpec(
      {
        kind: EMERGENCY_KINDS.HALT,
        jobId: liveJob.jobId,
        target: liveTarget,
        machineName: item.machineName,
        machineLabel: item.machineLabel,
        includesAirOff: Boolean(liveSameJobAir),
      },
      { activeJobs: jobs, airAlerts: airs },
    );
    if (
      latestSpec.title !== initialSpec.title
      || latestSpec.message !== initialSpec.message
      || latestSpec.confirmText !== initialSpec.confirmText
    ) {
      return STALE;
    }
    return { valid: true };
  }

  if (item.kind === EMERGENCY_KINDS.AIR_OFF) {
    const liveAir = airs.find((a) => a?.jobId === item.jobId);
    if (!liveAir || liveAir.canAcknowledge === false) return STALE;
    const liveTarget = liveAir.target || "";
    if ((origTarget || liveTarget) && !targetsMatchCanonical(origTarget, liveTarget)) return STALE;
    // 若该 jobId 此时已成为 stateUnknown，后端确认会顺带清停稳，必须重新核对
    if (jobs.some((j) => j?.stateUnknown && j.jobId === item.jobId)) return STALE;
    const latestSpec = resolveEmergencyConfirmSpec(
      {
        kind: EMERGENCY_KINDS.AIR_OFF,
        jobId: liveAir.jobId,
        target: liveTarget,
        machineName: item.machineName,
        machineLabel: item.machineLabel,
      },
      { activeJobs: jobs, airAlerts: airs },
    );
    if (
      latestSpec.title !== initialSpec.title
      || latestSpec.message !== initialSpec.message
      || latestSpec.confirmText !== initialSpec.confirmText
    ) {
      return STALE;
    }
    return { valid: true };
  }

  return STALE;
}
