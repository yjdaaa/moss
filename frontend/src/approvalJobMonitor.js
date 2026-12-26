import { extractWorkflowInfo, normalizeWorkflowStatus } from "./state/statusNormalize.js";

const VALID = new Set(["pending", "preparing", "running", "sending", "completed", "failed", "cancelled"]);
const NOT_STARTED_STATUSES = new Set(["preview_ready", "prepared"]);

/**
 * 确认“请求未送到后端（后端始终处于未启动态）”的最小连续次数与距发出最小时长：
 * - 至少连续 3 次明确收到 `preview_ready` / `prepared`（任何一次查不到/超时/断连都清零）；
 * - 距发出不少于 8000 ms：覆盖后端 SHA-256 复算、单次 TCP 建连上限 3000 ms、`$$` 握手上限 3000 ms
 *   以及反向代理 / 队列转发延迟，既避开请求还在路上的窗口，又防止请求没送到后端时永久锁死界面。
 */
export const NOT_STARTED_CONFIRM_COUNT = 3;
export const NOT_STARTED_MIN_ELAPSED_MS = 8000;

export function applyJobPoll(current, id, kind, response, options = {}) {
  if (!current || current.id !== id || current.kind !== kind) return current;
  const record = response?.data?.result;
  const raw = kind === "calibration" ? record?.status : extractWorkflowInfo(record || {}).rawStatus;
  const status = normalizeWorkflowStatus(raw);
  if (response?.ok && response?.data?.success && raw && NOT_STARTED_STATUSES.has(status) && !record?.send_result?.running) {
    const now = typeof options.now === "number" ? options.now : Date.now();
    const startedAt = Number(current.startedAt) || 0;
    const minCount = Number(options.minNotStartedCount ?? NOT_STARTED_CONFIRM_COUNT);
    const minElapsedMs = Number(options.minNotStartedElapsedMs ?? NOT_STARTED_MIN_ELAPSED_MS);
    const nextCount = (current.notStartedCount || 0) + 1;
    const notStartedConfirmed =
      nextCount >= minCount && startedAt > 0 && now - startedAt >= minElapsedMs;
    return {
      ...current,
      status: notStartedConfirmed ? status : current.status,
      connectionLost: false,
      pollFailures: 0,
      notStartedCount: nextCount,
      notStartedConfirmed,
    };
  }
  if (!(response?.ok && response?.data?.success && raw && VALID.has(status))) {
    return {
      ...current,
      connectionLost: true,
      pollFailures: (current.pollFailures || 0) + 1,
      notStartedCount: 0,
      notStartedConfirmed: false,
    };
  }
  const send = record?.send_result || {};
  const valid = Number.isFinite(send.total_lines) && send.total_lines > 0 && Number.isFinite(send.lines_sent) && send.lines_sent >= 0 && send.lines_sent <= totalLinesOr(send.total_lines);
  const manualAirOffHint = send.air_assist_manual_off_required && typeof send.manual_air_off_hint === "string"
    ? send.manual_air_off_hint.trim()
    : current.manualAirOffHint || "";
  const warnings = Array.isArray(send.warnings) && send.warnings.length > 0
    ? send.warnings.map((w) => (typeof w === "string" ? w.trim() : "")).filter(Boolean)
    : current.warnings;
  return {
    ...current,
    status,
    connectionLost: false,
    pollFailures: 0,
    notStartedCount: 0,
    notStartedConfirmed: false,
    target: send.target || current.target,
    progress: valid ? { sent: send.lines_sent, total: send.total_lines, target: "" } : current.progress,
    ...(manualAirOffHint ? { manualAirOffHint } : {}),
    ...(Array.isArray(warnings) && warnings.length > 0 ? { warnings } : {}),
  };
}
function totalLinesOr(total) {
  return total;
}
export function markStopRequested(current, id) {
  return current?.id === id ? { ...current, stopRequested: true } : current;
}
export function jobSafetyNotice(job) {
  const airHint = typeof job?.manualAirOffHint === "string" && job.manualAirOffHint.trim() ? job.manualAirOffHint.trim() : "";
  if (job?.connectionLost) {
    const base = "状态未知：暂时无法查询设备，机器可能仍在运行。正在重试；软件急停未送达时请使用实体急停。";
    return airHint ? `${base} ${airHint}` : base;
  }
  if (airHint) return airHint;
  if (job?.stopRequested) return "停止请求已发送，但尚未确认设备已停止。急停按钮仍然可用，请到设备旁确认。";
  if (Array.isArray(job?.warnings) && job.warnings.length > 0) {
    return job.warnings.map((w) => (typeof w === "string" ? w.trim() : "")).filter(Boolean).join("；");
  }
  return "";
}

/** One request at a time; bounded timeout and cleanup fence against late replies. */
export function startJobPolling(request, onResult, { intervalMs = 1000, timeoutMs = 5000 } = {}) {
  let stopped = false, timer, controller;
  const tick = async () => {
    controller = new AbortController();
    let deadline;
    const timeout = new Promise((resolve) => {
      deadline = setTimeout(() => { controller.abort(); resolve({ ok: false }); }, timeoutMs);
    });
    const response = await Promise.race([
      Promise.resolve().then(() => request(controller.signal)).catch(() => ({ ok: false })), timeout,
    ]);
    clearTimeout(deadline);
    if (stopped) return;
    onResult(response);
    if (!stopped) timer = setTimeout(tick, intervalMs);
  };
  timer = setTimeout(tick, 0);
  return () => { stopped = true; clearTimeout(timer); controller?.abort(); };
}
