/**
 * 急停请求时限（2026-11-05）：查询登记任务只读内存，给短时限；写 0x18 可能要新开串口/网口连接，
 * 时限稍长。超时只代表前端不再等，绝不当作“已停机”。
 */
export const ESTOP_LOOKUP_TIMEOUT_MS = 1500;
export const ESTOP_SEND_TIMEOUT_MS = 4000;
/** 顶栏急停最多等后端任务通道这么久，超时就让当前页面立刻按本页目标补发 0x18 */
export const ESTOP_PAGE_DEADLINE_MS = 800;

/**
 * 顶栏急停：直接查询后端持有的原设备任务通道，不依赖当前 React 页面。
 * 多任务时不擅自选择设备；请求成功只证明实时指令已写出，不证明物理停机。
 *
 * `connected` 为 `{ target, result }`：这台设备按下时已直接发过急停。任务就在这台上时等它的结果，成功即算停下，
 * 没成功才按任务编号再试；几条记录都在这台上也不算“多个停止目标”。
 */
export async function stopKnownJob(getTargets, sendStop, connected = null) {
  const targets = await getTargets("/api/jobs/stop-targets");
  const jobs = targets?.data?.result?.jobs;
  if (!targets?.ok || !targets?.data?.success || !Array.isArray(jobs)) {
    return { kind: "lookup_failed" };
  }
  if (jobs.length === 0) return { kind: "none" };
  const onConnected = (item) => Boolean(connected) && isSameEstopTarget(connected.target, item?.target);
  const elsewhere = jobs.filter((item) => !onConnected(item));
  if (elsewhere.length > 0 && elsewhere.length < jobs.length) {
    // B2：别的设备上也有任务时，先把当前已连接设备这台补发完（直发失败则按该台的任务编号换路重试），再报告其他设备
    const connectedJobs = jobs.filter(onConnected);
    const orderedConnected = [
      ...connectedJobs.filter((item) => item.state === "running"),
      ...connectedJobs.filter((item) => item.state !== "running"),
    ];
    let connectedResult = await connected.result;
    if (connectedResult?.kind !== "sent") {
      const retryMessages = [];
      for (const item of orderedConnected) {
        if (typeof item?.job_id !== "string" || !item.job_id.trim()) continue;
        const response = await sendStop("/api/safe-action", {
          action: "emergency_stop",
          confirmed: true,
          job_id: item.job_id,
          ...estopTargetFromDescription(item.target),
        });
        const msg = typeof response?.data?.result === "string" ? response.data.result : "";
        if (response?.ok && response?.data?.success) {
          connectedResult = { kind: "sent", message: msg };
          break;
        }
        if (msg) retryMessages.push(msg);
      }
      if (connectedResult?.kind !== "sent" && retryMessages.length > 0) {
        connectedResult = {
          kind: "failed",
          message: [connectedResult?.message, ...retryMessages].filter(Boolean).join("；"),
        };
      }
    }
    return { kind: "ambiguous", jobs: elsewhere, connectedResult };
  }
  let job = jobs[0];
  if (elsewhere.length === 0) {
    job = jobs.find((item) => item.state === "running") || job;
  } else if (jobs.length > 1) {
    const running = jobs.filter((item) => item && item.state === "running");
    const othersAllUnknown = jobs.every(
      (item) => item && (item.state === "running" || item.state === "unknown"),
    );
    const primaryTarget =
      running.length === 1 && typeof running[0]?.target === "string"
        ? running[0].target.trim()
        : "";
    const sameSingleTarget =
      primaryTarget !== "" &&
      jobs.every(
        (item) => typeof item?.target === "string" && item.target.trim() === primaryTarget,
      );
    if (running.length === 1 && othersAllUnknown && sameSingleTarget) {
      job = running[0];
    } else {
      return { kind: "ambiguous", jobs };
    }
  }
  if (typeof job.job_id !== "string" || !job.job_id.trim()) {
    return { kind: "lookup_failed" };
  }
  if (onConnected(job)) {
    const direct = await connected.result;
    if (direct.kind === "sent") return { ...direct, job };
  }
  const response = await sendStop("/api/safe-action", {
    action: "emergency_stop", confirmed: true, job_id: job.job_id,
    ...estopTargetFromDescription(job.target),
  });
  return {
    kind: response?.ok && response?.data?.success ? "sent" : "failed",
    job,
    message: typeof response?.data?.result === "string" ? response.data.result : "",
  };
}

/**
 * 页面表单 → `/api/safe-action` 的显式设备目标；目标没填时返回 null（绝不猜设备）。
 * 表单字段与发送请求一致：`connection_mode`、`port`、`baudrate`、`network_host`、`network_telnet_port`。
 */
export function estopTargetArgs(form) {
  if (!form) return null;
  if (form.connection_mode === "serial") {
    const port = String(form.port || "").trim();
    return port ? { connection_mode: "serial", port, baudrate: Number(form.baudrate) || 115200 } : null;
  }
  const host = String(form.network_host || "").trim();
  return host ? { connection_mode: "network", host, telnet_port: Number(form.network_telnet_port) || 23 } : null;
}

/**
 * 页面急停（2026-11-05）：先按任务编号走原设备通道；后端已找不到该任务时（刚全量发送完，
 * GRBL 缓冲区仍可能在执行；或任务从未登记），改按本页设备目标新开连接写 0x18。
 * 绝不退化为 workflow cancel——无活动任务时 cancel 不向设备写任何字节。
 */
export async function stopPageTarget(sendStop, { jobId, target } = {}) {
  const attempts = [];
  if (typeof jobId === "string" && jobId.trim()) {
    attempts.push({ action: "emergency_stop", confirmed: true, job_id: jobId.trim(), ...target });
  }
  if (target) attempts.push({ action: "emergency_stop", confirmed: true, ...target });
  if (attempts.length === 0) return { kind: "no_target" };
  const messages = [];
  for (const body of attempts) {
    const response = await sendStop("/api/safe-action", body);
    const message = typeof response?.data?.result === "string" ? response.data.result : "";
    if (response?.ok && response?.data?.success) {
      return { kind: "sent", via: body.job_id ? "job" : "target", message };
    }
    if (message) messages.push(message);
  }
  return { kind: "failed", message: messages.join("；") };
}

function estopAddressKey(target) {
  if (target?.connection_mode === "serial") {
    const port = /^com\d+$/i.test(target.port) ? target.port.toLowerCase() : target.port;
    return `serial:${port}@${target.baudrate}`;
  }
  if (target?.connection_mode === "network") {
    const host = target.host.toLowerCase().replace(/^\[|\]$/g, "");
    return `tcp:${host}:${target.telnet_port}`;
  }
  return "";
}

/** 将急停目标对象或后端 target 描述规范化为跨弹窗去重/顶替用的设备键；无法识别时返回空串。 */
export function estopTargetKey(target) {
  if (!target) return "";
  if (typeof target === "string") {
    const parsed = estopTargetFromDescription(target);
    return parsed ? estopAddressKey(parsed) : target.trim().toLowerCase();
  }
  return estopAddressKey(target);
}

/** 将急停目标对象或后端 target 描述格式化为面向用户的清晰设备地址（供失败提示指明哪台没停住）。 */
export function formatEstopTargetLabel(target) {
  if (!target) return "";
  if (typeof target === "string") {
    const parsed = estopTargetFromDescription(target);
    if (parsed) return formatEstopTargetLabel(parsed);
    return target.trim();
  }
  if (target.connection_mode === "serial") {
    const port = String(target.port || "").trim();
    if (!port) return "";
    return `${port}@${Number(target.baudrate) || 115200}`;
  }
  if (target.connection_mode === "network") {
    const host = String(target.host || "").trim();
    if (!host) return "";
    const formattedHost = host.includes(":") && !host.startsWith("[") ? `[${host}]` : host;
    return `${formattedHost}:${Number(target.telnet_port) || 23}`;
  }
  return "";
}

function isJobClaimedByPage(claimedTargets, job) {
  if (!job || !(claimedTargets instanceof Set) || claimedTargets.size === 0) return false;
  const parsed = estopTargetFromDescription(job.target);
  const addrKey = parsed ? estopAddressKey(parsed) : "";
  if (addrKey && claimedTargets.has(addrKey)) return true;
  const jobId = typeof job.job_id === "string" ? job.job_id.trim() : "";
  return Boolean(jobId && claimedTargets.has(`job:${jobId}`));
}

/** 活动作业或后端已连接 `target_key`（如 `serial:COM3:115200` / `network:127.0.0.1:23`）解析为急停目标参数。 */
export function estopTargetFromDescription(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (/^serial:/i.test(trimmed)) {
    const rest = trimmed.replace(/^serial:(?:\/\/)?/i, "").trim();
    // 空串口（如前端未选串口时的 `serial::115200`）不是有效目标，必须返回 null 才不会截断后续兜底
    if (!rest || /^[:@]/.test(rest)) return null;
    const match = rest.match(/^(.+)[:@](\d+)$/);
    if (match) {
      return estopTargetArgs({ connection_mode: "serial", port: match[1], baudrate: match[2] });
    }
    return estopTargetArgs({ connection_mode: "serial", port: rest, baudrate: 115200 });
  }
  const raw = trimmed.replace(/^(?:tcp:\/\/|network:)/i, "");
  const serial = raw.match(/^(.+)@(\d+)$/);
  if (serial) return estopTargetArgs({ connection_mode: "serial", port: serial[1], baudrate: serial[2] });
  const tcp = raw.match(/^(?:\[([^\]]+)\]|([^:\s/]+)):(\d+)$/);
  return tcp ? estopTargetArgs({ connection_mode: "network", network_host: tcp[1] || tcp[2], network_telnet_port: tcp[3] }) : null;
}

/**
 * 顶栏全局急停在后端无本机任务且当前页面未挂载页面级急停（如语音中心 `/voice`、摄像头 `/camera`）时的兜底目标：
 * 仅当本进程明确处于已连接状态（`connectionStatus.connected === true`）时才返回当前已连接机器目标，未连接时绝不按陈旧表单猜测设备。
 */
export function resolveConnectedFallbackEstopTarget(connectionStatus, fallbackForm = null) {
  if (!connectionStatus?.connected) return null;
  return (
    estopTargetFromDescription(connectionStatus.targetKey || "")
    || estopTargetFromDescription(connectionStatus.liveStatus?.target_key || "")
    || estopTargetArgs(fallbackForm)
  );
}

/**
 * 实际已连接设备的急停目标：只认后端报告的 `target_key`，不读表单；未明确连接时返回 null。
 */
export function connectedEstopTarget(connectionStatus) {
  if (connectionStatus?.connected !== true) return null;
  return (
    estopTargetFromDescription(connectionStatus.targetKey || "")
    || estopTargetFromDescription(connectionStatus.liveStatus?.target_key || "")
  );
}

/**
 * 页面急停目标再加上实际已连接设备（2026-12-11）：双通道界面允许只点另一张通道卡而不断开当前连接，
 * 表单选中的通道可能不是实际连接的通道。两者不同时都发 0x18——重复写到同一台设备无害，漏发才危险。
 */
export function withConnectedEstopTarget(context, connectionStatus) {
  const contexts = [context].flat().filter(Boolean);
  const live = connectedEstopTarget(connectionStatus);
  if (live && !contexts.some((item) => item.target && estopAddressKey(item.target) === estopAddressKey(live))) {
    contexts.push({ target: live });
  }
  return contexts;
}

/** 合并多个页面急停结果：任一目标未写出即按失败报告，提示用户使用实体急停。 */
export function mergePageEstopOutcomes(outcomes) {
  const list = outcomes.filter(Boolean);
  if (list.length === 0) return { kind: "no_target" };
  if (list.length === 1) return list[0];
  const message = list.map((item) => item.message).filter(Boolean).join("；");
  return { kind: list.every((item) => item.kind === "sent") ? "sent" : "failed", message };
}

/**
 * 进度坞急停目标：后端实时 `target_key` 优先，表单仅在读不到实时目标时兜底。
 * 双通道界面下表单选中的通道可能不是当前真实连接的通道，表单优先会把 0x18 发到错误设备。
 */
export function resolveLiveFirstEstopTarget(liveTargetKey, form = null) {
  return estopTargetFromDescription(liveTargetKey || "") || estopTargetArgs(form);
}

export function isSameEstopTarget(target, jobTarget) {
  if (!target || typeof jobTarget !== "string") return false;
  const raw = jobTarget.trim();
  const known = estopTargetFromDescription(raw);
  if (known) return estopAddressKey(target) === estopAddressKey(known);
  if (target.connection_mode === "serial") {
    return /^com\d+$/i.test(target.port) ? raw.toLowerCase() === target.port.toLowerCase() : raw === target.port;
  }
  const host = target.host.toLowerCase().replace(/^\[|\]$/g, "");
  return raw.toLowerCase() === `${host}:${target.telnet_port}`;
}

/** 旧的 unknown 记录与同一作业编号的其他设备都不能算已覆盖。 */
export function isJobCoveringPageTarget(stoppedJob, { jobId, target } = {}) {
  if (stoppedJob?.state !== "running") return false;
  if (isSameEstopTarget(target, stoppedJob.target)) return true;
  if (target && estopTargetFromDescription(stoppedJob.target)) return false;
  const trimmedJobId = typeof jobId === "string" ? jobId.trim() : "";
  return Boolean(trimmedJobId && stoppedJob.job_id === trimmedJobId);
}

export function claimEstopContext(detail, { jobId, target }) {
  if (isJobCoveringPageTarget(detail?.stoppedJob, { jobId, target })) return false;
  const jobKey = jobId && `job:${jobId}`;
  const key = estopAddressKey(target) || jobKey;
  if (detail?.isTargetHandled?.(key)) return false;
  detail?.claimTarget?.(key);
  if (jobKey) detail?.claimTarget?.(jobKey);
  return true;
}

export function visibleEstopContext(jobId, target, recordedTarget) {
  return { jobId: !target || isSameEstopTarget(target, recordedTarget) ? jobId : "", target };
}

export function drawEstopContexts({ active, target, inFlight = [], connectionStatus = null }) {
  const contexts = Array.from(inFlight, ({ jobId, target }) => ({ jobId, target, consume: active }));
  if (active && target) contexts.push({ target });
  return active ? withConnectedEstopTarget(contexts, connectionStatus) : contexts;
}

/** 逐个认领并向页面已知设备发急停，同一次操作中每个设备只请求一次。 */
export function createPageEstopResponder(getContext, run) {
  return (detail) => {
    let handled = false;
    for (const context of [getContext()].flat().filter(Boolean)) {
      const target = context.target || null;
      const jobId = typeof context.jobId === "string" ? context.jobId.trim() : "";
      if (!jobId && !target) continue;
      if (!claimEstopContext(detail, { jobId, target })) continue;
      void run({ jobId, target });
      handled ||= context.consume !== false;
    }
    return handled;
  };
}

const DEADLINE = Symbol("estop-page-deadline");

/**
 * 顶栏全局急停编排：先停后端登记的任务；当后端无任务、失败、多任务无法确定（ambiguous）、
 * 仅停了 `unknown` 旧记录或停的是其他设备时，同时触发当前页面向本页设备目标补发 0x18。
 *
 * 2026-11-05：页面补发不再无限排在任务查询之后——后端任务通道在 `pageDeadlineMs` 内没有结果
 * （查询或写出挂起）就立刻通知页面（不带 stoppedJob），页面按本页目标补发；后续结果不再重复通知。
 * 0x18 重复写到同一台设备无害，漏发才危险。
 *
 * 2026-12-25（用户确认“连着哪台就停哪台”）：`options.connectedTarget`（实际已连接设备，见 `connectedEstopTarget`）
 * 按下即直接发 0x18，不等任务查询；页面或任务通道没有报告这台设备时，结果放在 `connectedFallback`。
 * 任务查询照常进行，用来停下不在这台设备上的任务。
 *
 * 2026-12-24：谁都没停到时另发一次不带目标的急停，`untargeted` 是它的结果（Promise，未等待；没发则为 null）。
 */
export async function triggerTopbarEmergencyStop(getTargets, sendStop, notifyPage, options = {}) {
  const pageDeadlineMs = Number(options.pageDeadlineMs ?? ESTOP_PAGE_DEADLINE_MS);
  const setTimer = options.setTimer || setTimeout;
  const clearTimer = options.clearTimer || clearTimeout;
  const connectedTarget = options.connectedTarget || null;
  let notified = false;
  let pageHandled = false;
  let pageNotifiedEarly = false;
  let connectedFallback = null;
  const claimedTargets = new Set();
  const direct = options.preSentDirect || (connectedTarget ? sendEstopOnce(sendStop, connectedTarget) : null);
  const notify = (stoppedJob) => {
    if (notified) return;
    notified = true;
    if (typeof notifyPage === "function") {
      pageHandled = Boolean(notifyPage({ stoppedJob, claimedTargets }));
    }
    if (direct && !claimedTargets.has(estopAddressKey(connectedTarget))) connectedFallback = direct;
  };

  const known = Promise.resolve()
    .then(() => stopKnownJob(getTargets, sendStop, direct && { target: connectedTarget, result: direct }))
    .catch((error) => ({ kind: "lookup_failed", message: error instanceof Error ? error.message : String(error) }));
  let timer = null;
  const deadline = new Promise((resolve) => {
    timer = setTimer(() => resolve(DEADLINE), pageDeadlineMs > 0 ? pageDeadlineMs : 0);
  });
  const first = await Promise.race([known, deadline]);
  clearTimer(timer);
  if (first === DEADLINE) {
    pageNotifiedEarly = true;
    notify(null);
  }
  const outcome = await known;
  notify(outcome.kind === "sent" ? outcome.job : null);
  // 任务就在已连接设备上：直发与按任务编号发已合并到 outcome，同一台不重复报告；
  // 失败结果留在 outcome（由 outcomeTargetClaimed 判定是否已被页面接手），不再被 pageHandled 吞掉
  if (direct && isSameEstopTarget(connectedTarget, outcome.job?.target)) connectedFallback = null;
  const outcomeTargetClaimed = Boolean(outcome.job && isJobClaimedByPage(claimedTargets, outcome.job));
  // 界面不知道该停哪台：仍告诉后端按过急停，正在等刀路落盘、还没发到机器的请求才会作废；
  // 后端认得出设备（唯一任务或已配置的目标）时会照常写 0x18。不等它返回，调用方先把“请用实体急停”显示出来
  const untargeted = ["sent", "failed"].includes(outcome.kind) || pageHandled || connectedFallback
    ? null
    : sendEstopOnce(sendStop);
  const resolvedConnectedFallback = connectedFallback
    ? (outcome.connectedResult ?? (await connectedFallback))
    : null;
  return {
    ...outcome,
    pageHandled,
    pageNotifiedEarly,
    connectedTarget,
    outcomeTargetClaimed,
    connectedFallback: resolvedConnectedFallback,
    untargeted,
  };
}

/** 发一次急停；不给 `target` 时由后端按唯一任务或已配置的设备决定。 */
async function sendEstopOnce(sendStop, target = null) {
  try {
    const response = await sendStop("/api/safe-action", { action: "emergency_stop", confirmed: true, ...target });
    return {
      kind: response?.ok && response?.data?.success ? "sent" : "failed",
      message: typeof response?.data?.result === "string" ? response.data.result : "",
    };
  } catch (error) {
    return { kind: "failed", message: error instanceof Error ? error.message : String(error) };
  }
}

