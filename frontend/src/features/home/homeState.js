import { canResumeJob, sendProgressFromResult } from "../../shared/job/estopResumeState.js";
import { materialLook } from "../../materials/materialLook.js";
import { resolveLiveOverrideTarget } from "../../shared/device/registrationState.js";
import { matchesSearchQuery } from "../../shared/lib/searchHighlight.js";

/** 总则第 18 条：「最近刻过」后端筛选请求体。 */
export const RECENT_WORKS_REQUEST = Object.freeze({
  action: "recent",
  status_filter: Object.freeze(["sending", "completed", "cancelled", "failed"]),
  include_drafts: false,
  limit: 50,
});

/** 首页最低优先级“有没做完的草稿”横条查询请求体。 */
export const RECENT_DRAFTS_REQUEST = Object.freeze({
  action: "recent",
  status_filter: Object.freeze(["preview_ready"]),
  include_drafts: true,
  limit: 6,
});

const AI_ORIGINS = new Set(["voice", "mcp_bridge", "gateway"]);
const SOURCE_FALLBACK_NAME = Object.freeze({
  text: "文字作品",
  image: "图片作品",
  draw: "画板作品",
  gcode: "G 码作品",
});

const WEEKDAYS_ZH = Object.freeze(["周日", "周一", "周二", "周三", "周四", "周五", "周六"]);
const RECENT_DONE_WINDOW_MS = 30 * 60 * 1000;

export function isAiOrigin(workflow) {
  return AI_ORIGINS.has(String(workflow?.origin || "").toLowerCase());
}

/**
 * 按总则第 18 条筛选「最近刻过」：
 * 仅保留 sending / completed / failed，以及带 send_result 的 cancelled（等待批准时取消的没有 send_result，不算刻过）；
 * 同时排除草稿与 preview_ready。
 */
export function filterEngravedWorks(workflows) {
  if (!Array.isArray(workflows)) return [];
  return workflows.filter((wf) => {
    if (!wf || typeof wf !== "object" || !wf.workflow_id) return false;
    if (wf.draft === true) return false;
    const status = String(wf.status || "").toLowerCase();
    if (status === "sending" || status === "completed" || status === "failed") return true;
    if (status === "cancelled") {
      return Boolean(wf.send_result && typeof wf.send_result === "object");
    }
    return false;
  });
}

/** 从草稿 / preview_ready 列表里挑最新一条非 AI、未收起的未刻草稿。 */
export function findLatestDraft(workflows, dismissedIds = null) {
  if (!Array.isArray(workflows)) return null;
  const candidates = workflows.filter((wf) => {
    if (!wf || typeof wf !== "object" || !wf.workflow_id) return false;
    if (String(wf.status || "").toLowerCase() !== "preview_ready") return false;
    if (isAiOrigin(wf)) return false;
    if (dismissedIds?.has?.(wf.workflow_id)) return false;
    return true;
  });
  if (candidates.length === 0) return null;
  return candidates.find((wf) => wf.draft === true) || candidates[0];
}

function stripUploadPrefix(rawPath) {
  const base = String(rawPath || "").split(/[\\/]/).pop() || "";
  if (!base) return "";
  const stripped = base.replace(/^\d+_[0-9a-f]{6,16}_/i, "");
  return stripped.trim();
}

function cleanWorkName(workflow) {
  if (!workflow || typeof workflow !== "object") return "雕刻作品";
  if (typeof workflow.display_name === "string" && workflow.display_name.trim()) {
    return workflow.display_name.trim();
  }
  const input = workflow.input || {};
  const sourceType = String(workflow.source_type || "").toLowerCase();
  if (sourceType === "text" && typeof input.text === "string" && input.text.trim()) {
    const firstLine = input.text.split(/\r?\n/).map((line) => line.trim()).find(Boolean) || "";
    const chars = Array.from(firstLine);
    return chars.length > 20 ? `${chars.slice(0, 20).join("")}…` : firstLine;
  }
  const uploadedName = workflow.artifacts?.uploaded_image?.display_name;
  if (typeof uploadedName === "string" && uploadedName.trim()) {
    return uploadedName.trim();
  }
  const fileCandidate =
    input.image_file || input.image_path || input.gcode_file || input.gcode_path || "";
  const cleanedFile = stripUploadPrefix(fileCandidate);
  if (cleanedFile) return cleanedFile;
  return SOURCE_FALLBACK_NAME[sourceType] || "雕刻作品";
}

function extractWorkMaterial(workflow) {
  if (!workflow || typeof workflow !== "object") return "";
  const raw =
    workflow.input?.material
    || workflow.material
    || workflow.artifacts?.material
    || workflow.confirmation_snapshot?.material
    || "";
  return typeof raw === "string" ? raw.trim() : "";
}

function extractWorkThickness(workflow) {
  if (!workflow || typeof workflow !== "object") return "";
  const raw = Number(
    workflow.input?.thickness_mm
      ?? workflow.thickness_mm
      ?? workflow.artifacts?.thickness_mm
      ?? workflow.confirmation_snapshot?.thickness_mm,
  );
  return Number.isFinite(raw) && raw > 0 ? `${raw} mm` : "";
}

export function extractWorkThumbPath(workflow) {
  if (!workflow || typeof workflow !== "object") return "";
  // 画板单图层与多图层作品的 path_preview_file 是真实刀路/分层合成预览，image_file 只是画板原稿；
  // 其余作品（文字、照片、G 码、两点对位）通常只有 image_file，自动回落到 image_file。
  const candidates = [
    workflow.artifacts?.path_preview_file,
    workflow.artifacts?.image_file,
    workflow.web?.gcode_preview_url,
    workflow.web?.image_preview_url,
  ];
  for (const item of candidates) {
    if (typeof item === "string" && item.trim()) return item.trim();
  }
  return "";
}

function formatRelativeTime(unixSec, nowMs = Date.now()) {
  const sec = Number(unixSec);
  if (!Number.isFinite(sec) || sec <= 0) return "";
  const tsMs = sec * 1000;
  const diffMs = nowMs - tsMs;
  if (diffMs < 0) return "刚刚";
  const diffMin = Math.floor(diffMs / 60_000);
  if (diffMin < 1) return "刚刚";
  if (diffMin < 60) return `${diffMin} 分钟前`;
  const target = new Date(tsMs);
  const now = new Date(nowMs);
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startOfTarget = new Date(target.getFullYear(), target.getMonth(), target.getDate()).getTime();
  const dayGap = Math.round((startOfToday - startOfTarget) / 86_400_000);
  if (dayGap === 0) return `${Math.floor(diffMin / 60)} 小时前`;
  if (dayGap === 1) return "昨天";
  if (dayGap > 1 && dayGap < 7) return WEEKDAYS_ZH[target.getDay()];
  return `${target.getMonth() + 1} 月 ${target.getDate()} 日`;
}

function workBadge(workflow) {
  const status = String(workflow?.status || "").toLowerCase();
  if (status === "sending") return "正在刻";
  if (status === "cancelled") return "没刻完";
  if (status === "failed") return "未完成";
  if (isAiOrigin(workflow)) return "小智刻的";
  return null;
}

export function formatWorkCard(workflow, nowMs = Date.now()) {
  const material = extractWorkMaterial(workflow);
  const thickness = extractWorkThickness(workflow);
  const when = formatRelativeTime(workflow?.updated_at ?? workflow?.created_at, nowMs);
  const look = materialLook(material);
  return {
    id: String(workflow?.workflow_id || ""),
    workflow,
    name: cleanWorkName(workflow),
    sourceType: String(workflow?.source_type || "text").toLowerCase(),
    status: String(workflow?.status || "").toLowerCase(),
    isAi: isAiOrigin(workflow),
    material,
    thickness,
    when,
    meta: [material, when].filter(Boolean).join(" · "),
    thumbPath: extractWorkThumbPath(workflow),
    badge: workBadge(workflow),
    look,
  };
}

export function filterWorksByTab(works, tab) {
  if (!Array.isArray(works)) return [];
  if (tab === "completed") return works.filter((w) => w.status === "completed");
  if (tab === "incomplete") return works.filter((w) => w.status === "cancelled" || w.status === "failed");
  if (tab === "ai") return works.filter((w) => w.isAi);
  return works;
}

/** 按名字与材料筛选已格式化作品卡片（大小写不敏感，空格分隔多词同时匹配）。 */
export function filterWorksByQuery(works, query) {
  if (!Array.isArray(works)) return [];
  if (!String(query ?? "").trim()) return works;
  return works.filter((w) => matchesSearchQuery([w?.name, w?.material], query));
}

/** 分类筛选与关键词搜索叠加。 */
export function filterWorks(works, { tab = "all", query = "" } = {}) {
  return filterWorksByQuery(filterWorksByTab(works, tab), query);
}

/** 仅按控制器真实上报的 pins 推导报警线索；拿不到原因返回空串，绝不编造。 */
function resolveAlarmReason(liveStatus) {
  const pins = typeof liveStatus?.pins === "string" ? liveStatus.pins.toUpperCase() : "";
  if (pins.includes("E")) return "检测到急停信号";
  if (pins.includes("D")) return "检测到安全门打开";
  if (/[XYZ]/.test(pins)) return "触发限位开关";
  return "";
}

function resumablePercent(sendProgress) {
  const total = Number(sendProgress?.total) || 0;
  const done = Number(sendProgress?.resumable_from_line) || 0;
  if (total <= 0 || done <= 0) return null;
  return Math.max(1, Math.min(99, Math.floor((done / total) * 100)));
}

function jobLooksLikeEstop(job, wf, estopCount) {
  if (estopCount > 0) return true;
  const err = String(wf?.send_result?.error || wf?.send_result?.reason || job?.phaseText || "");
  return /急停|0x18|estop/i.test(err);
}

/**
 * 首页顶部横条优先级队列（按重要程度只展示第一条，其余收成“还有 N 条”）：
 * 1. 手动关气泵（air-off）
 * 2. 按过急停 / 停机未确认要确认停稳（halt）
 * 3. 机器报警（alarm）
 * 4. 停在 N% 可以接着刻（stopped）
 * 5. 没连机器（disconnected）
 * 6. 刻好了（done）
 * 7. 有没做完的草稿（draft）
 *
 * 区分“停下来可续雕”与“按过急停 / 未确认停机”时，严格结合记录状态 `status === "cancelled"` 与 `canResumeJob`，
 * 不单看 `stop-targets` 里是否有未知任务。
 */
export function resolveHomeBanners({
  airAlerts = [],
  activeJobs = [],
  connectionStatus = null,
  recentWorks = [],
  latestDraft = null,
  dryRunEnabled = false,
  estopCount = 0,
  justCompletedId = "",
  dismissedStoppedIds = null,
  dismissedDoneIds = null,
  dismissedDraftIds = null,
  nowMs = Date.now(),
  recentDoneWindowMs = RECENT_DONE_WINDOW_MS,
} = {}) {
  const items = [];
  const worksById = new Map();
  for (const wf of Array.isArray(recentWorks) ? recentWorks : []) {
    if (wf?.workflow_id) worksById.set(wf.workflow_id, wf);
  }
  const hasRunningJob = Array.isArray(activeJobs) && activeJobs.some((j) => j && !j.stateUnknown);
  const unknownJobs = Array.isArray(activeJobs) ? activeJobs.filter((j) => j?.stateUnknown) : [];

  const isResumableCancelWorkflow = (wf) => {
    if (!wf || String(wf.status || "").toLowerCase() !== "cancelled") return false;
    if (dismissedStoppedIds?.has?.(wf.workflow_id)) return false;
    const progress = sendProgressFromResult(wf.send_result);
    return canResumeJob(progress, "cancelled", dryRunEnabled);
  };

  // 1. 手动关气泵
  if (Array.isArray(airAlerts) && airAlerts.length > 0) {
    const first = airAlerts[0];
    items.push({
      id: `air-off:${first.jobId}`,
      kind: "air-off",
      bad: true,
      title: "请手动关闭气泵",
      detail: first.hint,
      alert: first,
      canAcknowledge: first.canAcknowledge !== false,
    });
  }

  // 2. 按过急停 / 停机未确认要确认停稳（排除已证实为温和取消可续雕的那一条）
  const haltJobs = unknownJobs.filter((job) => {
    const matchedWf = job.workflowId ? worksById.get(job.workflowId) : null;
    return !isResumableCancelWorkflow(matchedWf);
  });
  if (haltJobs.length > 0) {
    const first = haltJobs[0];
    const matchedWf = first.workflowId ? worksById.get(first.workflowId) : null;
    const isEstop = jobLooksLikeEstop(first, matchedWf, estopCount);
    items.push({
      id: `halt:${first.jobId}`,
      kind: "halt",
      bad: true,
      title: isEstop ? "已经按了急停" : "停机结果未确认",
      detail: "连接可能中断，机器可能仍在运行。请到机器旁确认激光已灭、激光头停稳（必要时按实体急停），再点「已经停稳」。",
      job: first,
      canAcknowledge: first.canAcknowledgeStop !== false,
    });
  }

  // 3. 机器报警（拿不到原因只说“雕刻机报警了”，不编造）
  if (connectionStatus?.connected === true && connectionStatus?.liveStatus?.state === "Alarm") {
    const reason = resolveAlarmReason(connectionStatus.liveStatus);
    items.push({
      id: "alarm",
      kind: "alarm",
      bad: true,
      title: reason ? `雕刻机报警了：${reason}` : "雕刻机报警了",
      detail: "先看看激光头有没有卡住东西，再解除。解除后位置会丢，要重新对准。",
    });
  }

  // 4. 停在 N% 可以接着刻（最新一条已刻记录为可续雕的温和取消，或未知任务对应可续雕的温和取消）
  let stoppedWf = null;
  if (!hasRunningJob) {
    const fromUnknown = unknownJobs
      .map((job) => (job.workflowId ? worksById.get(job.workflowId) : null))
      .find((wf) => isResumableCancelWorkflow(wf));
    if (fromUnknown) {
      stoppedWf = fromUnknown;
    } else if (recentWorks.length > 0 && isResumableCancelWorkflow(recentWorks[0])) {
      stoppedWf = recentWorks[0];
    }
  }
  if (stoppedWf) {
    const progress = sendProgressFromResult(stoppedWf.send_result);
    const pct = resumablePercent(progress);
    const card = formatWorkCard(stoppedWf, nowMs);
    items.push({
      id: `stopped:${stoppedWf.workflow_id}`,
      kind: "stopped",
      bad: false,
      title: pct !== null ? `「${card.name}」停在 ${pct}%` : `「${card.name}」停在半路`,
      detail: progress?.dry_run
        ? "空跑模式下停下来的，材料没挪动就能接着空跑。"
        : "材料没挪动，就能接着刻。",
      percent: pct,
      work: card,
      progress,
    });
  }

  // 5. 没连机器（仅明确 connected === false 时显示；状态未知 connected === null 时不误报未连接）
  if (connectionStatus?.connected === false) {
    items.push({
      id: "disconnected",
      kind: "disconnected",
      bad: false,
      title: "先连上雕刻机",
      detail: "给机器通电，和电脑连同一个 Wi-Fi，或者插 USB 线。也可以先看效果，回头再连。",
    });
  }

  // 6. 刻好了（最新一条刚完成且尚未收起）
  const newest = recentWorks[0];
  if (
    !hasRunningJob
    && newest
    && String(newest.status || "").toLowerCase() === "completed"
    && !dismissedDoneIds?.has?.(newest.workflow_id)
  ) {
    const updatedMs = Number(newest.updated_at ?? newest.created_at) * 1000;
    const isFresh =
      (justCompletedId && justCompletedId === newest.workflow_id)
      || (Number.isFinite(updatedMs) && updatedMs > 0 && nowMs - updatedMs <= recentDoneWindowMs);
    if (isFresh) {
      const card = formatWorkCard(newest, nowMs);
      items.push({
        id: `done:${newest.workflow_id}`,
        kind: "done",
        bad: false,
        title: `「${card.name}」刻好了`,
        detail: "等冷却再取。刻得怎么样？",
        work: card,
      });
    }
  }

  // 7. 有没做完的草稿
  if (latestDraft && !dismissedDraftIds?.has?.(latestDraft.workflow_id)) {
    const card = formatWorkCard(latestDraft, nowMs);
    const matLabel = [card.material, card.thickness].filter(Boolean).join(" ");
    items.push({
      id: `draft:${latestDraft.workflow_id}`,
      kind: "draft",
      bad: false,
      title: `接着做「${card.name}」`,
      detail: [matLabel, "还没刻，内容都留着"].filter(Boolean).join(" · "),
      work: card,
    });
  }

  return {
    primary: items[0] || null,
    rest: items.slice(1),
    all: items,
  };
}

const HOME_TINT_RULES = Object.freeze([
  ["wood-deep", /胡桃|walnut|黑檀|紫檀|鸡翅|柚木|teak|樱桃|cherry|红木|花梨|桃花心|mahogany|皮|leather|suede/i],
  ["wood", /椴木|松木|杨木|桦木|木|竹|软木|纸|卡片|basswood|plywood|wood|pine|mdf|bamboo|cork|cardboard|paper|kraft/i],
  ["acrylic", /亚克力|有机玻璃|玻璃|acrylic|plexi|pmma|glass/i],
  ["metal", /氧化|铝|钢|铁|金属|铜|钛|anodi[sz]ed|alumini?um|steel|metal|brass|titanium/i],
]);

/**
 * 首页正在雕刻大卡片的背景色分类：
 * - 木头/竹/软木/纸/皮偏暖；
 * - 金属/亚克力偏冷；
 * - 材料为空或认不出时用中性色，绝不硬套木色。
 */
export function resolveHomeJobTint(material) {
  const text = typeof material === "string" ? material.trim() : "";
  if (!text) return "neutral";
  return HOME_TINT_RULES.find(([, pattern]) => pattern.test(text))?.[0] ?? "neutral";
}

/**
 * 与任务面板 RunJob 保持完全一致的“微调”可用条件：
 * 仅正在流式发送且非状态未知、非走边框、非 SD 脱机、且可解析到原任务通道时可用。
 */
export function canTuneHomeJob(view, progress = null, stale = false) {
  if (stale || !view || view.framing || view.stateUnknown || !view.canCancel || !view.mode) {
    return false;
  }
  if (progress?.mode === "sd_offline") return false;
  const target = resolveLiveOverrideTarget({
    activeJobs: [view],
    currentWorkflow: view,
    requireWorkflowMatch: true,
  });
  return Boolean(target);
}

/**
 * 将 `useRunPanel` 提供的实时运行态整理为首页大卡片条目：
 * - `stateUnknown` 交由顶部的红色停稳横幅处理，不混进正在雕刻大卡片；
 * - 外部状态为 `Alarm` 交由红色报警横幅处理，不重复渲染外部占用大卡片；
 * - 轮询失败（stale）或 lostSend 时保留停止入口但绝不显示旧百分比。
 */
export function buildHomeRunItems({
  jobs = [],
  external = null,
  stale = false,
  lostSend = false,
  send = null,
  tracking = [],
  workFor = null,
  resolveMachineName = null,
  recentWorks = [],
} = {}) {
  const activeList = Array.isArray(jobs) ? jobs.filter((j) => j && !j.stateUnknown) : [];
  const findRecentCard = (workflowId) => {
    if (!workflowId || !Array.isArray(recentWorks)) return null;
    const hit = recentWorks.find((w) => w?.workflow_id === workflowId);
    return hit ? formatWorkCard(hit) : null;
  };
  const machineOf = (target) => (typeof resolveMachineName === "function" ? resolveMachineName(target) : "");

  if (activeList.length > 0) {
    return activeList.map((view) => {
      const work = typeof workFor === "function" ? workFor(view) : findRecentCard(view.workflowId);
      const current = Boolean(send?.activeWorkflowId && send.activeWorkflowId === view.workflowId && send.isJobActive);
      const progress = current ? send.sendProgress : work?.workflow?.send_result || null;
      return {
        kind: "job",
        key: view.jobId || view.workflowId || `job-${view.target || "unknown"}`,
        view,
        work,
        progress,
        machineName: machineOf(view.target),
        stale: Boolean(stale),
      };
    });
  }

  if (lostSend && send?.activeWorkflowId) {
    const work = findRecentCard(send.activeWorkflowId);
    return [{
      kind: "lost-send",
      key: `lost:${send.activeWorkflowId}`,
      workflowId: send.activeWorkflowId,
      work,
      machineName: machineOf(send.sendProgress?.target || ""),
      target: send.sendProgress?.target || "",
      notice: send.pollSafetyNotice || "状态未知，机器可能仍在运行，请到现场确认",
      stale: true,
    }];
  }

  if (external && external.state !== "Alarm") {
    const sdPercent = Number.isFinite(external.sd_percent)
      ? Math.max(0, Math.min(100, Math.round(external.sd_percent)))
      : null;
    return [{
      kind: "external",
      key: `ext:${external.target_key || external.state || "busy"}`,
      external,
      machineName: machineOf(external.target_key),
      sdPercent,
      stale: false,
    }];
  }

  if ((Array.isArray(tracking) && tracking.length > 0) || send?.isJobActive) {
    const wfId = send?.activeWorkflowId || "";
    const work = findRecentCard(wfId);
    const prog = send?.sendProgress || null;
    const total = Number(prog?.total_lines) || 0;
    const sent = Number(prog?.lines_sent) || 0;
    const percent = !stale && total > 0 ? Math.max(0, Math.min(100, Math.floor((sent / total) * 100))) : null;
    return [{
      kind: "sending",
      key: `sending:${wfId || tracking[0] || "pending"}`,
      workflowId: wfId,
      work,
      progress: prog,
      machineName: machineOf(prog?.target || ""),
      target: prog?.target || "",
      percent,
      stale: Boolean(stale),
    }];
  }

  return [];
}

/** 电脑端首页标题：无在刻任务时问“想刻点什么？”，有任务时如实反映任务类型。 */
export function resolveHomeRunHeading(items) {
  if (!Array.isArray(items) || items.length === 0) return "想刻点什么？";
  if (items.every((item) => item.stale)) return "机器状态未知";
  if (items.every((item) => item.kind === "job" && item.view?.framing)) return "正在走边框";
  if (items.every((item) => item.kind === "job" && !item.view?.framing && !item.view?.workflowId)) return "机器正在动";
  if (items.length === 1 && items[0].kind === "external") return "激光机忙碌中";
  if (items.length === 1 && items[0].kind === "sending") return "正在发送";
  return "正在雕刻";
}
