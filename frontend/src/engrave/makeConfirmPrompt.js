import { framingShapeText } from "../aiPreviewState.js";
import { formatLayerSummaryRows } from "../jobSummaryView.js";
import { formatDryRunConfirmNotice } from "../laserBenchPrompt.js";
import { normalizeContentFingerprint } from "../repeatSendGuard.js";
import {
  actualParamsText,
  controllerOverrideWarning,
  workbenchPreviewWarnings,
  workbenchSendWarnings,
} from "../workbenchParams.js";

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

function resolveOriginDisplay(workflow, dimensions) {
  if (workflow?.registration) return "第 2 个标记点（两点对位）";
  const origin = workflow?.artifacts?.origin;
  if (origin === "center") return "木牌中心";
  if (origin === "lower_left") return workflow?.source_type === "image" ? "图片左下角" : "图案左下角";
  const note = dimensions?.originNote || workflow?.artifacts?.origin_note || "";
  if (note.includes("中心")) return "木牌中心";
  if (note.includes("左下角")) return "图案左下角";
  if (workflow?.source_type === "gcode") return "按 G 码文件内起点";
  return note || "以当前激光头位置为准";
}

function resolveOriginKind(workflow, dimensions) {
  if (workflow?.registration) return "point2";
  const origin = workflow?.artifacts?.origin;
  if (origin === "center" || origin === "lower_left") return origin;
  const note = dimensions?.originNote || workflow?.artifacts?.origin_note || "";
  if (note.includes("中心")) return "center";
  if (note) return "lower_left";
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

/**
 * 构造新版创作弹层（MakeSheet）的开刻确认框参数，直接喂给 `appDialog.js::showConfirm`。
 * 包含：材料、大小、预计时间、功率和速度（含外框切割双工序 / G 码按文件内参数 / 多图层逐层清单）、
 * 激光头位置、目标设备，以及全部现有风险提醒（空跑、软限位、超速、气泵、倍率非 100%、SHA 尚未冻结）；
 * 重复刻同一份强制要求勾选“我已经换了料，或挪了位置”。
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
  safetyWarning = "",
  sendWarnings = [],
  controllerOverride = null,
  dryRunStatus = null,
  offlineSd = false,
} = {}) {
  const rawSha = String(
    workflow?.confirmation_snapshot?.gcode_sha256 || workflow?.artifacts?.gcode_sha256 || "",
  ).trim();
  const sha256 = normalizeContentFingerprint(rawSha) || rawSha;
  const normalizedLast = normalizeContentFingerprint(lastSentSha256) || String(lastSentSha256 || "").trim();
  const isRepeat = Boolean(sha256 && normalizedLast && sha256.toLowerCase() === normalizedLast.toLowerCase());
  const repeatUnknown = Boolean(!sha256 && normalizedLast);

  const isDryRun = Boolean(dryRunStatus?.enabled);
  const isGcode = workflow?.source_type === "gcode";
  const actualLine = actualParamsText(workflow, { includeSource: false })
    .replace(/^轮廓描边 · /, "")
    .replace(/^功率 /, "");
  const paramsDisplay = actualLine || (isGcode ? "按文件内参数" : "未知");
  const durationText = formatEstimatedDuration(timeEstimate || workflow?.artifacts?.time_estimate) || "未知";

  const items = [
    { label: "材料", value: resolveMaterialDisplay(workflow, material, thickness, surfaceOnly) },
    { label: "大小", value: resolveSizeDisplay(workflow, dimensions) },
    { label: "预计时间", value: durationText },
    { label: "功率和速度", value: paramsDisplay, mono: !isGcode && Boolean(actualLine) },
    { label: "激光头位置", value: resolveOriginDisplay(workflow, dimensions) },
    { label: "目标设备", value: targetLabel || "当前连接设备", mono: true },
  ];

  // 若存在多图层（画板复用），逐层展开不可省略
  if (Array.isArray(workflow?.artifacts?.layers) && workflow.artifacts.layers.length > 0) {
    for (const row of formatLayerSummaryRows(workflow.artifacts.layers)) {
      items.push({ label: row.label, value: row.value, mono: true });
    }
  }

  if (offlineSd) {
    items.push({ label: "下发方式", value: "存到机器 SD 卡里刻（不可续雕、不可实时微调）" });
  }

  const dryRunNotice = formatDryRunConfirmNotice(dryRunStatus);
  const repeatUnknownNotice = repeatUnknown
    ? workflow?.artifacts?.gcode_materializing
      ? "刀路仍在后台生成，还拿不到 SHA-256，无法比对是否与上次相同；若刚刻过同一图案，请确认已换料或挪位置。"
      : "当前刀路缺少 SHA-256，无法比对是否与上次相同；若刚刻过同一图案，请确认已换料或挪位置。"
    : "";

  const riskWarnings = dedupeWarnings([
    dryRunNotice,
    repeatUnknownNotice,
    ...workbenchPreviewWarnings(workflow),
    ...(Array.isArray(sendWarnings) ? sendWarnings : []),
    controllerOverrideWarning(controllerOverride),
    safetyWarning,
  ]);

  const safetyLine = isDryRun
    ? "激光头会实际移动，请确认机器周围无障碍物，手和工具远离台面。"
    : "请确认你在机器旁边，材料放稳，排风已开，戴好护目镜。";
  const formatSentence = (s) => (/[。！？]$/.test(s) ? s : `${s}。`);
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
    origin: resolveOriginKind(workflow, dimensions),
    sha256,
    isRepeat,
    repeatUnknown,
    warnings: riskWarnings,
  };
}

/** 构造新版走边框确认框参数（appDialog 清单 + 警告条）。 */
export function buildMakeFramingDialogOptions({ req, workflow, targetLabel = "", dimensions = null } = {}) {
  const w = Math.round((Number(req?.max_x) - Number(req?.min_x)) * 10) / 10;
  const h = Math.round((Number(req?.max_y) - Number(req?.min_y)) * 10) / 10;
  return {
    title: "先走一圈边框？",
    message: `激光不亮，激光头将${framingShapeText(req)}走一遍再回到起点。`,
    tone: "warning",
    items: [
      { label: "范围", value: `${w} × ${h} mm` },
      { label: "从哪里开始", value: resolveOriginDisplay(workflow, dimensions) },
      { label: "目标设备", value: targetLabel || "当前连接设备", mono: true },
    ],
    warning: {
      tone: "warn",
      text: "激光头会动，手和工具先离开台面；运行期间随时可按急停。",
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
} = {}) {
  const safeStart = Math.max(1, Number(startLine) || 1);
  const safeTotal = Number(totalLines) || 0;
  const paramsLine = actualParamsText(workflow, { includeSource: false }) || "按原任务参数";
  const riskWarnings = dedupeWarnings([
    formatDryRunConfirmNotice(dryRunStatus),
    ...workbenchPreviewWarnings(workflow),
    ...(Array.isArray(sendWarnings) ? sendWarnings : workbenchSendWarnings(null, workflow)),
    controllerOverrideWarning(controllerOverride),
    safetyWarning,
  ]);
  return {
    title: "确认断点续雕？",
    message: "激光马上会亮，将自动发 $X 解锁后从断点继续。",
    tone: "warning",
    items: [
      { label: "材料", value: resolveMaterialDisplay(workflow, material, thickness, surfaceOnly) },
      { label: "续雕位置", value: `第 ${safeStart}${safeTotal > 0 ? ` / ${safeTotal}` : ""} 行`, mono: true },
      { label: "功率和速度", value: paramsLine, mono: true },
      { label: "目标设备", value: targetLabel || "当前连接设备", mono: true },
    ],
    warning: {
      tone: "warn",
      text: [
        ...riskWarnings,
        "请确认材料没有挪动、激光头没有丢步偏移，排风已开并戴好护目镜；如坐标系已偏请点取消重新对刀。",
      ].join("\n"),
    },
    confirmText: `确认从第 ${safeStart} 行续雕`,
    cancelText: "取消",
    defaultFocus: "cancel",
  };
}
