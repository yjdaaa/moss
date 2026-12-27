import { getJson, DEFAULT_READ_TIMEOUT_MS } from "../../api/client.js";
import { registerLaunchedDesign } from "./repeatSendGuard.js";
import { extractWorkflowInfo, normalizeWorkflowStatus } from "../../state/statusNormalize.js";

const VALID = new Set(["pending", "preparing", "running", "sending", "completed", "failed", "cancelled"]);
const LAUNCH_RUNNING_STATUSES = new Set(["preparing", "running", "sending"]);
const LAUNCH_IN_FLIGHT_STATES = new Set(["materializing", "waiting_approval", "connecting", "unknown"]);

let generation = "";
export const GENERATION_UNAVAILABLE = "未取得服务启动代次，请检查连接后重新确认开刻。";

export function syncLaunchGeneration(value) {
  generation = typeof value === "string" && /^[a-f0-9]{32}$/.test(value) ? value : "";
}

export async function createLaunchId(fetchInfo = getJson) {
  if (!generation) {
    const info = await fetchInfo("/api/system/info", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
    if (info?.ok && info.data?.success) syncLaunchGeneration(info.data.result?.launch_generation);
  }
  if (!generation) return "";
  const bytes = globalThis.crypto.getRandomValues(new Uint8Array(16));
  const nonce = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  return "lnch-" + generation + "-" + nonce;
}

/** 后端说这个启动编号在重启前发出、已经处理过或正在处理：同一请求可能已经开刻过，不能当成“没发出去”。 */
const LAUNCH_RESULT_UNSURE_CODES = new Set(["launch_before_restart", "launch_already_settled", "launch_in_progress"]);

/** 开刻请求的结果说不准（没有回音，或后端认出是重复的编号）：按启动编号核实，不报失败、不放开重发。 */
export function isLaunchResultUnsure(res) {
  const code = res?.data?.detail?.error_code;
  // 下一次确认前从系统信息刷新，不重放旧请求。
  if (code === "launch_before_restart") generation = "";
  return res?.status === 0 || LAUNCH_RESULT_UNSURE_CODES.has(code);
}

function normalizeProgress(send, fallback) {
  const valid =
    Number.isFinite(send?.total_lines)
    && send.total_lines > 0
    && Number.isFinite(send?.lines_sent)
    && send.lines_sent >= 0
    && send.lines_sent <= send.total_lines;
  return valid ? { sent: send.lines_sent, total: send.total_lines, target: "" } : fallback;
}

function extractNotices(send, current) {
  const manualAirOffHint = send?.air_assist_manual_off_required && typeof send?.manual_air_off_hint === "string"
    ? send.manual_air_off_hint.trim()
    : current.manualAirOffHint || "";
  const warnings = Array.isArray(send?.warnings) && send.warnings.length > 0
    ? send.warnings.map((w) => (typeof w === "string" ? w.trim() : "")).filter(Boolean)
    : current.warnings;
  return { manualAirOffHint, warnings };
}

/**
 * 合并一次任务状态轮询（或 `pollLaunchStatusAndVoid` 返回的原子作废结果）：
 * - 携带 `launch`（启动编号真实进度）时，严格以后端登记的启动阶段为准：
 *   - `materializing` / `waiting_approval` / `connecting` / `unknown`：绝不解锁、保留“状态未知”提醒；
 *   - `voided` / `rejected`：后端已原子确认未启动（或已作废并保证后续晚到请求一律拒发），置位 `launchVoidConfirmed: true`；
 *   - `started` / `finished`：后端确认本次启动已跑起或已结束，按本次真实进度/终态跟踪，绝不把旧 `cancelled` 或 `preview_ready` 混为本次结果。
 * - 不含 `launch` 且仍在 `awaitingLaunch` 时，保持“状态未知”不解锁（仅在明确 `running === true` 时跟进）。
 */
export const LAUNCH_INDETERMINATE_MESSAGE =
  "无法确认这次有没有开始过，请先到机器旁看看，再决定要不要重刻";
export const REPEAT_MATERIAL_CHECK_LABEL = "我已经换了料，或挪了位置";

export function applyJobPoll(current, id, kind, response) {
  if (!current || current.id !== id || current.kind !== kind) return current;
  if (!(response?.ok && response?.data?.success)) {
    return {
      ...current,
      connectionLost: true,
      pollFailures: (current.pollFailures || 0) + 1,
      launchVoidConfirmed: false,
      launchIndeterminate: false,
    };
  }
  const record = response?.data?.result || {};
  const launch = record?.launch && typeof record.launch === "object" && typeof record.launch.state === "string"
    ? record.launch
    : null;
  const alreadyStarted = Boolean(current.launchConfirmedStarted || !current.awaitingLaunch);

  if (launch) {
    const state = launch.state;
    if (state === "started" || state === "finished") {
      // 本次还在跑：记录里可能仍是上一次留下的终态和断点（接着刻），不能拿来当本次结果；结束只认 finished
      const started = state === "started";
      // 同一任务后来又刻过：记录里的状态和进度是后一次的，不能拿来当这一次的
      const terminalUnavailable = !started && launch.error_code === "launch_terminal_unavailable";
      const send = launch.send_result || {};
      const status = normalizeWorkflowStatus(
        started
          ? kind === "calibration" ? record?.status : extractWorkflowInfo(record).rawStatus
          : launch.terminal_status || (terminalUnavailable ? "failed" : record?.status),
      );
      const nextStatus = started
        ? LAUNCH_RUNNING_STATUSES.has(status) ? status : "sending"
        : VALID.has(status) ? status : "failed";
      const { manualAirOffHint, warnings } = extractNotices(send, current);
      return {
        ...current,
        status: nextStatus,
        connectionLost: false,
        pollFailures: 0,
        awaitingLaunch: false,
        launchConfirmedStarted: true,
        launchState: state,
        launchVoidConfirmed: false,
        launchIndeterminate: false,
        ...(terminalUnavailable && launch.error ? { launchError: String(launch.error) } : {}),
        target: send.target || launch.target || current.target,
        progress: terminalUnavailable ? null : normalizeProgress(send, current.progress),
        ...(manualAirOffHint ? { manualAirOffHint } : {}),
        ...(Array.isArray(warnings) && warnings.length > 0 ? { warnings } : {}),
      };
    }
    if (!alreadyStarted || state === "indeterminate") {
      if (state === "indeterminate") {
        return {
          ...current,
          status: "launch_indeterminate",
          progress: null,
          connectionLost: false,
          pollFailures: 0,
          awaitingLaunch: false,
          launchState: "indeterminate",
          launchVoidConfirmed: false,
          launchIndeterminate: true,
          launchError:
            typeof launch.error === "string" && launch.error.trim()
              ? launch.error.trim()
              : LAUNCH_INDETERMINATE_MESSAGE,
          launchErrorCode:
            typeof launch.error_code === "string" && launch.error_code.trim()
              ? launch.error_code.trim()
              : "launch_indeterminate",
        };
      }
      if (state === "voided" || state === "rejected") {
        return {
          ...current,
          status: state === "voided" ? "not_started" : "launch_rejected",
          connectionLost: false,
          pollFailures: 0,
          awaitingLaunch: false,
          launchState: state,
          launchVoidConfirmed: true,
          launchIndeterminate: false,
          launchError: typeof launch.error === "string" ? launch.error.trim() : "",
          launchErrorCode: typeof launch.error_code === "string" ? launch.error_code.trim() : "",
        };
      }
      if (LAUNCH_IN_FLIGHT_STATES.has(state)) {
        return {
          ...current,
          connectionLost: true,
          pollFailures: 0,
          awaitingLaunch: true,
          launchState: state,
          launchVoidConfirmed: false,
          launchIndeterminate: false,
          approvalId: typeof launch.approval_id === "string" ? launch.approval_id : current.approvalId || "",
        };
      }
    }
    if (record.send_result?.launch_id && record.send_result.launch_id !== current.launchId) {
      return { ...current, connectionLost: true };
    }
  }

  const raw = kind === "calibration" ? record?.status : extractWorkflowInfo(record).rawStatus;
  const status = normalizeWorkflowStatus(raw);
  // 正在等待确认本次启动且后端响应未带 launch 对象（例如旧测试桩）：绝不能把 preview_ready / prepared / 旧 cancelled 当作本次结果
  if (current.awaitingLaunch) {
    if (!(raw && (status === "sending" || status === "running") && record?.send_result?.running)) {
      return {
        ...current,
        connectionLost: true,
        pollFailures: (current.pollFailures || 0) + 1,
        launchVoidConfirmed: false,
        launchIndeterminate: false,
      };
    }
  }
  if (!(raw && VALID.has(status))) {
    return {
      ...current,
      connectionLost: true,
      pollFailures: (current.pollFailures || 0) + 1,
      launchVoidConfirmed: false,
      launchIndeterminate: false,
    };
  }
  const send = record?.send_result || {};
  const { manualAirOffHint, warnings } = extractNotices(send, current);
  return {
    ...current,
    status,
    connectionLost: false,
    pollFailures: 0,
    awaitingLaunch: false,
    launchConfirmedStarted: true,
    launchVoidConfirmed: false,
    launchIndeterminate: false,
    target: send.target || current.target,
    progress: normalizeProgress(send, current.progress),
    ...(manualAirOffHint ? { manualAirOffHint } : {}),
    ...(Array.isArray(warnings) && warnings.length > 0 ? { warnings } : {}),
  };
}

/**
 * 一次带启动编号的状态查询：后端答 `launch.state === "unknown"` 且尚未确认过启动（`allowVoid` 为真）时，
 * 立即先请求后端原子作废（`POST /api/launches/void`）。
 * - 一旦后端确认过 `started`/`finished`，调用方传入 `allowVoid: false`，此后不再作废；
 * - 作废成功返回 `voided` / `rejected` / `started` / `finished` / `connecting` / `indeterminate` 时，把结果合回响应；
 * - 作废请求本身断连/超时/失败时返回 `{ ok: false }`，前端继续保持“状态未知”锁死并重试，绝不提前解锁。
 */
export async function pollLaunchStatusAndVoid({
  fetchStatus,
  voidLaunch,
  launchId = "",
  allowVoid = true,
  signal = undefined,
}) {
  const statusRes = await fetchStatus(signal);
  if (
    !allowVoid
    || !launchId
    || !(statusRes?.ok && statusRes?.data?.success)
    || statusRes?.data?.result?.launch?.state !== "unknown"
  ) {
    return statusRes;
  }
  const voidRes = await voidLaunch(launchId, signal);
  if (!(voidRes?.ok && voidRes?.data?.success && voidRes?.data?.result)) {
    return { ok: false, status: voidRes?.status ?? 0, data: voidRes?.data ?? null };
  }
  const launch = voidRes.data.result;
  const prevResult = statusRes.data.result || {};
  return {
    ok: true,
    status: voidRes.status ?? 200,
    data: {
      success: true,
      result: {
        ...prevResult,
        ...(launch.terminal_status ? { status: launch.terminal_status } : {}),
        send_result: launch.send_result ?? null,
        launch,
      },
    },
  };
}

/**
 * 展示用的任务数据：状态和进度与 `applyJobPoll` 判断终态时用的是同一份。
 * 记录顶层可能还是实时进度盖上的“发送中”，或上一次留下的终态，直接展示会和已停止的轮询对不上。
 */
export function pollDisplayData(data, state) {
  const launch = data?.result?.launch;
  if (!["started", "finished", "indeterminate"].includes(launch?.state)) return data;
  return {
    ...data,
    result: {
      ...data.result,
      status: state.status,
      send_result: launch.send_result ?? null,
    },
  };
}

// 同一编号只有一条审批监听，页面切换不影响已经提交的请求。
const approvalWatches = new Map();

export function watchApprovedLaunch({ design, expiresAt = 0, postJsonFn, startPollingFn = startJobPolling,
  nowMs = Date.now, onResolved, calibration = false }) {
  const { workflowId, launchId } = design;
  if (approvalWatches.has(launchId)) return approvalWatches.get(launchId);
  // 审批最长 10 分钟。后端审批库一直读不出来时会一直答 waiting_approval，到这里不再等
  const giveUpAt = nowMs() + 15 * 60_000;
  const deadline = expiresAt > 0 ? expiresAt * 1000 : giveUpAt;
  const stop = () => {
    approvalWatches.delete(launchId);
    cancel();
  };
  const cancel = startPollingFn(
    (signal) => calibration
      ? postJsonFn("/api/material-lab/status", { calibration_id: workflowId, launch_id: launchId }, { signal })
      : postJsonFn("/api/workflow", { action: "status", workflow_id: workflowId, launch_id: launchId }, { signal }),
    (res) => {
      const record = res?.ok && res.data?.success ? res.data.result : null;
      const launch = record?.launch;
      const state = !launch?.launch_id || launch.launch_id === launchId ? launch?.state : "";
      if (!["started", "finished", "indeterminate", "rejected", "voided"].includes(state)) {
        // 后端明确还在等批准时由后端判到期，本机时钟只用于查不到状态的情况
        if (nowMs() < (state === "waiting_approval" ? giveUpAt : deadline) || state === "connecting" || state === "materializing") return;
        res = { ok: true, data: { success: true, result: { launch: { launch_id: launchId, state: "indeterminate" } } } };
      }
      stop();
      if (state !== "rejected" && state !== "voided") registerLaunchedDesign(design, res.data.result);
      onResolved?.(res);
    },
    { intervalMs: 2000 },
  );
  approvalWatches.set(launchId, stop);
  return stop;
}

export function markStopRequested(current, id) {
  return current?.id === id ? { ...current, stopRequested: true } : current;
}

export function launchNotStartedMessage(job) {
  if (job?.launchState === "rejected" && typeof job?.launchError === "string" && job.launchError.trim()) {
    return job.launchError.trim();
  }
  return "没有发出去，机器未启动，可以重试。";
}

export function launchIndeterminateMessage(job) {
  if (typeof job?.launchError === "string" && job.launchError.trim()) {
    return job.launchError.trim();
  }
  return LAUNCH_INDETERMINATE_MESSAGE;
}

export function jobSafetyNotice(job) {
  const airHint = typeof job?.manualAirOffHint === "string" && job.manualAirOffHint.trim() ? job.manualAirOffHint.trim() : "";
  if (job?.launchState === "waiting_approval") {
    const base = "状态未知：请求已提交，正在等待电脑端 MOSS 批准，请勿重复发送；必要时请使用实体急停。";
    return airHint ? `${base} ${airHint}` : base;
  }
  if (job?.launchState === "materializing" || job?.launchState === "connecting") {
    const base = "状态未知：后端正在准备刀路或连接设备，请勿重复发送；必要时请使用实体急停。";
    return airHint ? `${base} ${airHint}` : base;
  }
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
  let stopped = false;
  let timer;
  let controller;
  const tick = async () => {
    controller = new AbortController();
    let deadline;
    const timeout = new Promise((resolve) => {
      deadline = setTimeout(() => {
        controller.abort();
        resolve({ ok: false });
      }, timeoutMs);
    });
    const response = await Promise.race([
      Promise.resolve().then(() => request(controller.signal)).catch(() => ({ ok: false })),
      timeout,
    ]);
    clearTimeout(deadline);
    if (stopped) return;
    onResult(response);
    if (!stopped) timer = setTimeout(tick, intervalMs);
  };
  timer = setTimeout(tick, 0);
  return () => {
    stopped = true;
    clearTimeout(timer);
    controller?.abort();
  };
}
