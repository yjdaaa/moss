import { framingShapeText } from "../shared/job/aiPreviewState.js";
import { formatLayerSummaryRows } from "../shared/engrave/jobSummaryView.js";
import { formatDryRunConfirmNotice } from "../shared/device/laserBenchPrompt.js";
import { freezeLaunchedDesign, isRepeatDesign, normalizeContentFingerprint } from "../shared/job/repeatSendGuard.js";
import {
  actualParamsText,
  controllerOverrideWarning,
  workbenchPreviewWarnings,
  workbenchSendWarnings,
} from "../shared/engrave/workbenchParams.js";

/** 把预计秒数格式化为大白话时长，如“约 2 分 44 秒”或“约 35 秒”。 */
export function formatEstimatedDuration(timeEstimate) {
  const sec = Number(timeEstimate?.estimated_seconds);
  if (!Number.isFinite(sec) || sec <= 0) return "";
  if (sec < 60) return `约 ${Math.max(1, Math.round(sec))} 秒`;
  const mins = Math.floor(sec / 60);
  const rem = Math.round(sec % 60);
  if (rem === 0) return `约 ${mins} 分钟`;
  return `约 ${mins} 分 ${String(rem).padStart(2, "0")} 秒`;
}

function dedupeWarnings(list) {
  const seen = new Set();
  const out = [];
  for (const item of list) {
    const text = typeof item === "string" ? item.trim() : "";
    if (text && !seen.has(text)) {
      seen.add(text);
      out.push(text);
    }
  }
  return out;
}

/**
 * 照片选“正中间”起刻时的过扫描滑行提示：
 * 只有光栅照片有滑行区；走边框只走图案本身，正式刻时左右各多滑行一个过扫描距离（不出光）。
 * 数值取后端真实字段 `artifacts.scan_options.overscan_mm`，取不到就不写数字。
 */
export function photoCenterOverscanNote(workflow, { forFraming = false } = {}) {
  if (!workflow || workflow.source_type !== "image") return "";
  if (workflow.artifacts?.origin !== "center") return "";
  if (workflow.artifacts?.engraving_mode === "outline") return "";
  const raw = workflow.artifacts?.scan_options?.overscan_mm;
  const mm = raw === null || raw === undefined || raw === "" ? NaN : Number(raw);
  const hasRealMm = Number.isFinite(mm) && mm > 0;
  const mmText = hasRealMm ? `${Number((Math.round(mm * 10) / 10).toFixed(1))} mm` : "";
  if (forFraming) {
    return hasRealMm
      ? `走边框只走图案本身；正式刻时左右各会多滑行 ${mmText}（不出光），请留够左右空余。`
      : "走边框只走图案本身；正式刻时左右各会多滑行一段过扫描距离（不出光），请留够左右空余。";
  }
  return hasRealMm
    ? `正式刻时左右各会多滑行 ${mmText}（不出光，走边框不含这段），请确认左右留够空余。`
    : "正式刻时左右各会多滑行一段过扫描距离（不出光，走边框不含这段），请确认左右留够空余。";
}

function stripUploadPrefix(rawPath) {
  const base = String(rawPath || "").split(/[\\/]/).pop() || "";
  return base.replace(/^\d+_[0-9a-f]{6,16}_/i, "").trim();
}

function resolveContentDisplay(workflow) {
  if (!workflow || typeof workflow !== "object") return "雕刻任务";
  const src = String(workflow.source_type || "").toLowerCase();
  const input = workflow.input || {};
  const displayName = typeof workflow.display_name === "string" ? workflow.display_name.trim() : "";
  if (src === "text") {
    const raw = typeof input.text === "string" ? input.text : displayName;
    const firstLine = raw.split(/\r?\n/).map((line) => line.trim()).find(Boolean) || "";
    if (firstLine) {
      const chars = Array.from(firstLine);
      const text = chars.length > 20 ? `${chars.slice(0, 20).join("")}…` : firstLine;
      return `文字“${text}”`;
    }
    return "文字";
  }
  if (src === "image") {
    const name =
      (typeof workflow.artifacts?.uploaded_image?.display_name === "string" && workflow.artifacts.uploaded_image.display_name.trim())
      || displayName
      || stripUploadPrefix(input.image_file || input.image_path || workflow.artifacts?.source_image_file);
    return name ? `照片“${name}”` : "照片";
  }
  if (src === "gcode") {
    const name =
      displayName
      || stripUploadPrefix(input.gcode_file || input.gcode_path || workflow.artifacts?.gcode_file);
    return name ? `G 码“${name}”` : "G 码文件";
  }
  if (src === "draw") {
    return displayName || "画板图案";
  }
  return displayName || "雕刻任务";
}

function resolveOriginDisplay(workflow) {
  if (workflow?.registration) return "第 2 个标记点（两点对位）";
  if (workflow?.source_type === "gcode") return "按文件里的起点（X0 Y0）";
  const origin = workflow?.artifacts?.origin;
  if (origin === "center") return "正中间";
  if (origin === "lower_left") return "左下角";
  return "以当前激光头位置为准";
}

function resolveOriginKind(workflow) {
  if (workflow?.registration) return "point2";
  if (workflow?.source_type === "gcode") return null;
  const origin = workflow?.artifacts?.origin;
  if (origin === "center" || origin === "lower_left") return origin;
  return null;
}

function resolveMaterialDisplay(workflow, material, thickness, surfaceOnly = false) {
  const mat = workflow?.artifacts?.material || material || "—";
  if (surfaceOnly) return `${mat} · 表面`;
  const th = workflow?.artifacts?.thickness_mm ?? thickness;
  return th ? `${mat} ${th} mm` : mat;
}

function resolveSizeDisplay(workflow, dimensions) {
  const w = Number(dimensions?.width ?? workflow?.artifacts?.width_mm);
  const h = Number(dimensions?.height ?? workflow?.artifacts?.height_mm);
  if (Number.isFinite(w) && Number.isFinite(h) && w > 0 && h > 0) {
    const fmt = (n) => (Math.abs(n - Math.round(n)) < 0.05 ? String(Math.round(n)) : n.toFixed(1));
    return `${fmt(w)} × ${fmt(h)} mm`;
  }
  return "未知";
}

const formatSentence = (s) => (/[。！？]$/.test(s) ? s : `${s}。`);

/**
 * 构造统一开刻确认框参数（开刻弹层 `AppDialog` 与画板 `SendConfirmDialog` 共用）：
 * 统一字段顺序：刻什么、材料、大小、时间、功率和速度、激光头位置、目标设备；
 * 另附多图层清单 / SD 卡提示及全部风险提醒（空跑、软限位、超速、气泵、倍率非 100%、SHA 尚未冻结、
 * 照片正中间过扫描滑行提示）；重复刻同一份强制要求勾选“我已经换了料，或挪了位置”。
 */
export function buildMakeConfirmDialogOptions({
  workflow,
  material,
  thickness,
  surfaceOnly = false,
  targetLabel = "",
  dimensions = null,
  timeEstimate = null,
  lastSentSha256 = "",
  forceRepeat = false,
  safetyWarning = "",
  sendWarnings = [],
  controllerOverride = null,
  dryRunStatus = null,
  offlineSd = false,
} = {}) {
  const design = freezeLaunchedDesign({ record: workflow });
  const sha256 = normalizeContentFingerprint(design.gcodeSha) || design.gcodeSha;
  const isRepeat = forceRepeat || isRepeatDesign(design, lastSentSha256);
  const repeatUnknown = Boolean(!sha256 && lastSentSha256);

  const isDryRun = Boolean(dryRunStatus?.enabled);
  const isGcode = workflow?.source_type === "gcode";
  const actualLine = actualParamsText(workflow, { includeSource: false })
    .replace(/^轮廓描边 · /, "")
    .replace(/^功率 /, "");
  const paramsDisplay = actualLine || (isGcode ? "按文件内参数" : "未知");
  const durationText = formatEstimatedDuration(timeEstimate || workflow?.artifacts?.time_estimate) || "未知";
  const originKind = resolveOriginKind(workflow);

  const items = [
    { label: "刻什么", value: resolveContentDisplay(workflow) },
    { label: "材料", value: resolveMaterialDisplay(workflow, material, thickness, surfaceOnly) },
    { label: "大小", value: resolveSizeDisplay(workflow, dimensions) },
    { label: "时间", value: durationText },
    { label: "功率和速度", value: paramsDisplay },
    { label: "激光头位置", value: resolveOriginDisplay(workflow), ...(originKind ? { origin: originKind } : {}) },
    { label: "目标设备", value: targetLabel || "当前连接设备", mono: true },
  ];

  // 与画板逐层清单共用格式。旧记录缺少的遍数和吹气状态不能用显示默认值补齐。
  const layers = workflow?.artifacts?.layers;
  if (Array.isArray(layers)) {
    const present = layers.filter((layer) => layer && typeof layer === "object");
    for (const [i, row] of formatLayerSummaryRows(present).entries()) {
      const layer = present[i];
      const value = [
        (layer.kind || layer.mode) && row.craftLabel,
        row.powerPercent !== null && `功率 ${row.powerText}`,
        row.feedRate !== null && row.feedText,
        Number(layer.passes) > 0 && row.passesText,
        typeof layer.air === "boolean" && `吹气 ${row.airText}`,
      ].filter(Boolean).join(" · ");
      if (value) items.push({ label: row.label, value });
    }
  }

  if (offlineSd) {
    items.push({ label: "下发方式", value: "存到机器 SD 卡里刻（停了不能接着刻、不能边刻边调）" });
  }

  const dryRunNotice = formatDryRunConfirmNotice(dryRunStatus);
  const repeatUnknownNotice = repeatUnknown
    ? workflow?.artifacts?.gcode_materializing
      ? "刀路仍在后台生成，还拿不到 SHA-256，无法比对是否与上次相同；若刚刻过同一图案，请确认已换料或挪位置。"
      : "当前刀路缺少 SHA-256，无法比对是否与上次相同；若刚刻过同一图案，请确认已换料或挪位置。"
    : "";
  const overscanNotice = photoCenterOverscanNote(workflow, { forFraming: false });

  const riskWarnings = dedupeWarnings([
    dryRunNotice,
    repeatUnknownNotice,
    overscanNotice,
    ...workbenchPreviewWarnings(workflow),
    ...(Array.isArray(sendWarnings) ? sendWarnings : []),
    controllerOverrideWarning(controllerOverride),
    safetyWarning,
  ]);

  const safetyLine = isDryRun
    ? "激光头会实际移动，请确认机器周围无障碍物，手和工具远离台面。"
    : "请确认你在机器旁边，材料放稳，排风已开，戴好护目镜。";
  const warningText = [...riskWarnings.map(formatSentence), safetyLine].join("\n");

  return {
    title: isDryRun ? "开始空跑？" : isRepeat ? "相同内容再次雕刻？" : "开始雕刻？",
    message: isDryRun ? "空跑开着，激光不会亮，只是走一遍。" : "激光马上会亮，请先看一眼。",
    tone: "warning",
    items,
    warning: {
      tone: "warn",
      text: warningText,
    },
    requireCheck: isRepeat ? "这份刚刻过。我已经换了料，或挪了位置" : null,
    confirmText: isDryRun ? "确认空跑" : "确认开刻",
    cancelText: "取消",
    danger: isRepeat,
    defaultFocus: "cancel",
    origin: resolveOriginKind(workflow),
    sha256,
    isRepeat,
    repeatUnknown,
    warnings: riskWarnings,
  };
}

/** 构造新版走边框确认框参数（appDialog 清单 + 警告条；照片正中间时附过扫描滑行提醒）。 */
export function buildMakeFramingDialogOptions({ req, workflow, targetLabel = "" } = {}) {
  const w = Math.round((Number(req?.max_x) - Number(req?.min_x)) * 10) / 10;
  const h = Math.round((Number(req?.max_y) - Number(req?.min_y)) * 10) / 10;
  const overscanNotice = photoCenterOverscanNote(workflow, { forFraming: true });
  const warnLines = dedupeWarnings([
    overscanNotice,
    "激光头会动，手和工具先离开台面；运行期间随时可按急停。",
  ]);
  return {
    title: "先走一圈边框？",
    message: `激光不亮，激光头将${framingShapeText(req)}走一遍再回到起点。`,
    tone: "warning",
    items: [
      { label: "范围", value: `${w} × ${h} mm` },
      { label: "从哪里开始", value: resolveOriginDisplay(workflow) },
      { label: "目标设备", value: targetLabel || "当前连接设备", mono: true },
    ],
    warning: {
      tone: "warn",
      text: warnLines.map(formatSentence).join("\n"),
    },
    confirmText: "开始走边框",
    cancelText: "取消",
    defaultFocus: "cancel",
  };
}

/** 构造新版断点续雕确认框参数（appDialog 清单 + 警告条）。 */
export function buildMakeResumeDialogOptions({
  workflow,
  material,
  thickness,
  surfaceOnly = false,
  targetLabel = "",
  startLine = 1,
  totalLines = 0,
  safetyWarning = "",
  sendWarnings = [],
  controllerOverride = null,
  dryRunStatus = null,
  forceRepeat = false,
} = {}) {
  const safeStart = Math.max(1, Number(startLine) || 1);
  const safeTotal = Number(totalLines) || 0;
  const paramsLine =
    actualParamsText(workflow, { includeSource: false }).replace(/^轮廓描边 · /, "").replace(/^功率 /, "")
    || "按原任务参数";
  const riskWarnings = dedupeWarnings([
    formatDryRunConfirmNotice(dryRunStatus),
    ...workbenchPreviewWarnings(workflow),
    ...(Array.isArray(sendWarnings) ? sendWarnings : workbenchSendWarnings(null, workflow)),
    controllerOverrideWarning(controllerOverride),
    safetyWarning,
  ]);
  return {
    title: "接着刻？",
    message: "激光马上会亮，会先解除报警，再从停下的地方继续。",
    tone: "warning",
    items: [
      { label: "材料", value: resolveMaterialDisplay(workflow, material, thickness, surfaceOnly) },
      { label: "从哪里接", value: `第 ${safeStart}${safeTotal > 0 ? ` / ${safeTotal}` : ""} 行` },
      { label: "功率和速度", value: paramsLine },
      { label: "目标设备", value: targetLabel || "当前连接设备", mono: true },
    ],
    warning: {
      tone: "warn",
      text: [
        ...riskWarnings.map(formatSentence),
        "请确认材料没有挪动、激光头没有丢步偏移，排风已开并戴好护目镜；如坐标系已偏请点取消重新对刀。",
      ].join("\n"),
    },
    ...(forceRepeat ? { requireCheck: "上次可能已刻过。我已经换了料，或挪了位置", danger: true } : {}),
    confirmText: `从第 ${safeStart} 行接着刻`,
    cancelText: "取消",
    defaultFocus: "cancel",
  };
}
