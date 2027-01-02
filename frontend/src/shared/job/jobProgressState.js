/**
 * 激光任务进度浮层的纯逻辑（2026-11-02 用户决定）。
 *
 * 数据只来自后端只读接口 `GET /api/jobs/stop-targets`（已带 workflow_id / phase / lines_sent /
 * total_lines / elapsed_ms / mode / target）。这里只做展示换算与载荷构造，不包含任何设备写入；
 * 停止动作一律走既有 `/api/workflow {action:"cancel"}` 与 `/api/safe-action {action:"emergency_stop"}`。
 */
import { resolveActiveLayerAtPreparedLine } from "../engrave/jobSummaryView.js";
import { estopTargetFromDescription } from "./globalEstop.js";

const DEFAULT_MANUAL_AIR_OFF_HINT =
  "连接中断或停机未确认，软件无法确保已发送 M9 关闭气泵，请立即到机器旁检查并手动关闭气泵";

/** 浮层轮询间隔（毫秒）。 */
export const JOB_POLL_MS = 1000;

/** 任务从运行列表消失后，浮层保留终态提示的时长。 */
export const JOB_LINGER_MS = 5000;

/** `mm:ss`；负数与非数字都按 0 处理。 */
export function formatDuration(milliseconds) {
  const ms = Number(milliseconds);
  if (!Number.isFinite(ms) || ms <= 0) return "00:00";
  const total = Math.floor(ms / 1000);
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
}

/** 已发百分比；总行数未知时返回 null（界面显示“进度未知”，不编造 0%）。 */
export function jobPercent(job) {
  const total = Number(job?.total_lines) || 0;
  const sent = Number(job?.lines_sent) || 0;
  if (total <= 0) return null;
  return Math.max(0, Math.min(100, Math.floor((sent / total) * 100)));
}

/** 剩余时间估算：按已发比例线性外推；样本不足时返回空字符串，界面不显示。 */
export function jobRemainingText(job) {
  const total = Number(job?.total_lines) || 0;
  const sent = Number(job?.lines_sent) || 0;
  const elapsed = Number(job?.elapsed_ms) || 0;
  if (sent <= 0 || total <= sent || elapsed <= 0) return "";
  const remaining = (elapsed * (total - sent)) / sent;
  return `剩余约 ${formatDuration(remaining)}`;
}

/** 阶段文案：后端 phase 只有 streaming / awaiting_completion，未知态明确写“进度未知”。 */
export function jobPhaseText(job) {
  if (!job || job.state === "unknown") return "进度未知（连接异常，可试急停并在机器旁确认）";
  if (isFramingJob(job)) return job.paused === true ? "走边框已暂停（不出光）" : "正在走边框（不出光）";
  if (job.phase === "awaiting_completion") return "代码已发完，等待设备完成";
  if (job.phase === "streaming") return "正在发送 G-code";
  return "运行中";
}

/** 走边框作业（`framing-…`，2026-11-18）：可以暂停 / 继续 / 停止，没有断点可记、没有 G-code 可下载。 */
export function isFramingJob(job) {
  const id = typeof job?.job_id === "string" ? job.job_id : typeof job?.workflow_id === "string" ? job.workflow_id : "";
  return id.trim().startsWith("framing-");
}

function lookupWorkflowLayers(workflowLayers, workflowId) {
  if (!workflowLayers || !workflowId) return null;
  if (workflowLayers instanceof Map) return workflowLayers.get(workflowId) || null;
  if (typeof workflowLayers === "object") return workflowLayers[workflowId] || null;
  return null;
}

/** 单条任务的展示视图。停不掉的字段一律为 null，界面据此隐藏按钮。 */
export function jobView(job, { canAcknowledgeStop = true, layers = null } = {}) {
  const jobId = typeof job?.job_id === "string" && job.job_id.trim() ? job.job_id.trim() : "";
  const workflowId = typeof job?.workflow_id === "string" && job.workflow_id.trim() ? job.workflow_id.trim() : "";
  const percent = jobPercent(job);
  const sent = Number(job?.lines_sent) || 0;
  const total = Number(job?.total_lines) || 0;
  const unknown = job?.state === "unknown" || percent === null;
  const framing = isFramingJob(job);
  const rawLayers = Array.isArray(layers) ? layers : Array.isArray(job?.layers) ? job.layers : null;
  const activeLayer = !framing && job?.state !== "unknown" && rawLayers
    ? resolveActiveLayerAtPreparedLine(rawLayers, sent)
    : null;
  const manualAirOffRequired = job?.air_assist_manual_off_required === true;
  const manualAirOffHint = typeof job?.manual_air_off_hint === "string" && job.manual_air_off_hint.trim()
    ? job.manual_air_off_hint.trim()
    : "";
  return {
    framing,
    paused: framing && job?.paused === true,
    // 暂停 / 继续 / 停止走边框只对还在走的边框；未知态只剩急停与确认停稳
    canControlFraming: framing && Boolean(jobId) && job?.state !== "unknown",
    jobId,
    workflowId,
    unknown,
    // 后端明确报告“状态未知”（连接异常、结果未知）；与“总行数未知所以没有百分比”不同，全局提示只认这个
    stateUnknown: job?.state === "unknown",
    ...(job?.state === "unknown" && confirmationFields(job)),
    percent,
    percentText: percent === null ? "进度未知" : `${percent}%`,
    linesText: total > 0 ? `已发 ${sent} / ${total} 行` : "已发行数未知",
    elapsedText: `用时 ${formatDuration(job?.elapsed_ms)}`,
    remainingText: jobRemainingText(job),
    phaseText: jobPhaseText(job),
    activeLayer,
    layerText: activeLayer ? activeLayer.progressText : "",
    airAssistUsed: job?.air_assist_used === true,
    manualAirOffRequired,
    manualAirOffHint,
    target: typeof job?.target === "string" ? job.target : "",
    mode: job?.mode === "serial" ? "串口" : job?.mode === "network" ? "网络" : "",
    canCancel: !framing && Boolean(workflowId) && job?.state !== "unknown",
    canEstop: Boolean(jobId),
    canAcknowledgeStop: Boolean(jobId) && job?.state === "unknown" && canAcknowledgeStop !== false,
    // 「取消」只在知道 workflow_id 且非未知态时可用；未知态保留软急停重试入口，但须在机器旁确认。
    cancelHint: framing
      ? ""
      : !workflowId
      ? "单步动作（移头、点射等）不支持记断点取消"
      : job?.state === "unknown"
        ? "连接状态未知，无法温和取消，请用急停并在机器旁确认"
        : "",
  };
}

/** 接口载荷 → 视图数组；非法输入按空列表处理，避免一个坏字段整块消失。 */
export function jobsView(payload, { workflowLayers = null } = {}) {
  const jobs = Array.isArray(payload?.jobs) ? payload.jobs : Array.isArray(payload) ? payload : [];
  const canAck =
    payload && typeof payload === "object" && !Array.isArray(payload)
      ? payload.can_acknowledge_stop !== false
      : true;
  return jobs
    .filter((job) => job && (job.job_id || job.workflow_id))
    .map((job) => {
      const wfId = typeof job?.workflow_id === "string" ? job.workflow_id.trim() : "";
      return jobView(job, {
        canAcknowledgeStop: canAck,
        layers: lookupWorkflowLayers(workflowLayers, wfId),
      });
    })
    .sort((a, b) => (a.jobId || a.workflowId).localeCompare(b.jobId || b.workflowId));
}

/**
 * 提取需人工现场确认关闭气泵的持续性提醒（来自 `manual_air_off_alerts` 或 `jobs[].air_assist_manual_off_required`）。
 * 后续走边框或非气泵任务覆盖 `uncertain_jobs` 后，`manual_air_off_alerts` 仍保留到用户点「我已关闭气泵」确认。
 */
export function manualAirOffAlertsView(payload) {
  if (!payload || typeof payload !== "object" || Array.isArray(payload)) return [];
  const canAck = payload.can_acknowledge_stop !== false;
  const byKey = new Map();
  const addEntry = (raw) => {
    if (!raw || typeof raw !== "object") return;
    const jobId = typeof raw.job_id === "string" && raw.job_id.trim() ? raw.job_id.trim() : "";
    if (!jobId) return;
    const target = typeof raw.target === "string" ? raw.target.trim() : "";
    const hint = typeof raw.manual_air_off_hint === "string" && raw.manual_air_off_hint.trim()
      ? raw.manual_air_off_hint.trim()
      : DEFAULT_MANUAL_AIR_OFF_HINT;
    const token = typeof raw.confirm_token === "string" ? raw.confirm_token : "";
    // 同一条提醒可能同时出现在气泵列表和任务上，按凭证加编号收成一条。凭证相同但编号不同是两台机器，不能并掉。
    const dedupKey = token ? `token:${token}|job:${jobId}` : target ? `target:${target}` : `job:${jobId}`;
    byKey.set(dedupKey, {
      jobId,
      target,
      hint,
      canAcknowledge: canAck,
      ...confirmationFields(raw),
    });
  };
  if (Array.isArray(payload.manual_air_off_alerts)) {
    for (const alert of payload.manual_air_off_alerts) addEntry(alert);
  }
  if (Array.isArray(payload.jobs)) {
    for (const job of payload.jobs) {
      if (job?.air_assist_manual_off_required === true) addEntry(job);
    }
  }
  return [...byKey.values()].sort((a, b) => a.jobId.localeCompare(b.jobId));
}

/** 温和取消：走既有 `/api/workflow` cancel，记录断点，可续雕。 */
export function cancelPayload(view) {
  return { action: "cancel", workflow_id: view?.workflowId || "" };
}

/** 急停：走既有 `/api/safe-action` 的实时 0x18 通道，必须显式 confirmed。同一编号只在一台机器上时请求体与原来一样，只带任务编号；列表里同一编号出现在多台机器上才带这台的地址。 */
export function estopPayload(view, jobs) {
  const body = { action: "emergency_stop", confirmed: true, job_id: view?.jobId || "" };
  const id = view?.jobId || "";
  const machines = new Set();
  for (const job of Array.isArray(jobs) ? jobs : []) {
    if ((job?.jobId || "") !== id) continue;
    const target = typeof job?.target === "string" ? job.target.trim() : "";
    if (target) machines.add(target);
  }
  if (machines.size <= 1) return body;
  const target = estopTargetFromDescription(view?.target);
  return target ? { ...body, ...target } : body;
}

/** 任务浮层列表键：任务编号、机器、状态。急停会换凭证，键不能跟着变，否则按钮重建把点击丢掉。 */
export function jobDockKey(job) {
  const id = job?.jobId || job?.workflowId || "";
  const machine = typeof job?.target === "string" ? job.target : "";
  const state = job?.stateUnknown ? "unknown" : job?.framing ? "framing" : "running";
  return `${id}|${machine}|${state}`;
}

/** 走边框控制：走既有 `/api/safe-action`，带 job_id 只作用于这次走边框；继续会让机器再动，须显式 confirmed。 */
export function framingControlPayload(view, action) {
  const payload = { action, job_id: view?.jobId || "" };
  if (action === "resume") payload.confirmed = true;
  return payload;
}

/** 走边框控制请求的结果提示：严格模式下“继续”返回 202 待批准，不能显示成已经继续（2026-11-18）。 */
export function framingControlNote(action, res) {
  if (res?.status === 202 || res?.data?.result?.status === "approval_required") {
    return "已发到电脑等待批准：在电脑上的 MOSS 批准后才会继续走";
  }
  if (!res?.ok || !res?.data?.success) {
    return `操作失败：${res?.data?.result || "请重试，要停下请用急停"}`;
  }
  return {
    pause: "走边框已暂停，激光头停在原地",
    resume: "走边框继续",
    stop_framing: "已停止走边框：激光头停在半路，开刻前请挪回起点或重新走边框",
  }[action] || "已发送";
}

function confirmationFields(raw) {
  const fields = {};
  if (typeof raw?.confirm_token === "string" && raw.confirm_token) {
    fields.confirmToken = raw.confirm_token;
    fields.clearsStop = raw.clears_stop === true;
    fields.clearsAir = raw.clears_air === true;
  }
  if (raw?.recovered === true) {
    fields.recovered = true;
    const started = Number(raw.started_at);
    if (Number.isFinite(started) && started > 0) fields.startedAt = started;
  }
  return fields;
}

/** 未知态人工现场核对停稳后移除卡片：走 `/api/jobs/acknowledge-stop`，必须显式 confirmed。 */
export function acknowledgeStopPayload(view) {
  return { job_id: view?.jobId || "", confirmed: true, ...(view?.confirmToken && { confirm_token: view.confirmToken }) };
}

/** 现场核对并手动关闭气泵后确认清除提醒：复用 `/api/jobs/acknowledge-stop`，携带 `job_id` 与 `confirmed: true`。 */
export function acknowledgeAirOffPayload(alertOrJobId) {
  const jobId = typeof alertOrJobId === "string"
    ? alertOrJobId.trim()
    : typeof alertOrJobId?.jobId === "string"
      ? alertOrJobId.jobId.trim()
      : "";
  return acknowledgeStopPayload({ jobId, confirmToken: alertOrJobId?.confirmToken });
}

/** 从 workflow 状态载荷里找 G-code 下载地址；找不到返回空字符串（界面隐藏按钮）。 */
export function jobGcodeUrl(status) {
  const map = status && typeof status === "object" ? status : {};
  const direct = map.gcode_download_url || map?.web?.gcode_download_url;
  if (typeof direct === "string" && direct.trim()) return direct.trim();
  const name = map?.artifacts?.gcode_file || map.gcode_file;
  if (typeof name === "string" && name.trim()) return `/preview?path=${encodeURIComponent(name.trim())}&download=1`;
  return "";
}
