// 立体查看弹层（TwinSheet）纯状态与几何计算：
// - 永远按真实刀路尺寸 1:1 显示（toolpathScaleX/Y 恒为 1），绝不读取旧页本地材料配置；
// - 用同一套无特判数学公式支持左下角起点和正中间（含负坐标）起点，确保图案完整居中落在木板上；
// - 实时雕刻进度读不到时明确标为未知，绝不拿旧数字冒充实时。

import { YISU_V1_PROFILE } from "../../twinState.js";
import { normalizeWorkflowStatus } from "../../state/statusNormalize.js";

function clamp(v, min, max) {
  return Math.min(max, Math.max(min, v));
}

function round1(v) {
  return Number(Number(v || 0).toFixed(1));
}

export function extractSourceMaterialName(source) {
  return (
    source?.artifacts?.material ||
    source?.material ||
    source?.input?.material ||
    source?.confirmation_snapshot?.material ||
    "椴木"
  );
}

export function extractSourceThicknessMm(source) {
  const raw =
    source?.artifacts?.thickness_mm ??
    source?.thickness_mm ??
    source?.input?.thickness_mm ??
    source?.confirmation_snapshot?.thickness_mm;
  const num = Number(raw);
  return Number.isFinite(num) && num > 0 ? clamp(num, 0.5, 20) : 3;
}

/**
 * 推断刀路起点类型（仅用于诊断与测试核对，落位几何公式对两种起点完全统一）：
 * - 图案同时跨越正负 X/Y 且几何中心接近 (0,0) → `"center"`（正中间起点）
 * - 否则 → `"bottom_left"`（左下角或正向坐标起点）
 */
export function detectToolpathOriginKind(bounds) {
  if (!bounds) return "bottom_left";
  const minX = Number(bounds.minX) || 0;
  const maxX = Number(bounds.maxX) || 0;
  const minY = Number(bounds.minY) || 0;
  const maxY = Number(bounds.maxY) || 0;
  const w = Math.max(0, maxX - minX);
  const h = Math.max(0, maxY - minY);
  if (minX < -0.25 && maxX > 0.25 && Math.abs((minX + maxX) / 2) <= Math.max(2, w * 0.15)) {
    return "center";
  }
  if (minY < -0.25 && maxY > 0.25 && Math.abs((minY + maxY) / 2) <= Math.max(2, h * 0.15)) {
    return "center";
  }
  return "bottom_left";
}

/**
 * 计算立体查看弹层的真实工作区与木板/刀路世界坐标：
 * - 不读取旧 `moss_yisu_material_config_v1`；
 * - `toolpathScaleX = 1, toolpathScaleY = 1` 恒不变形；
 * - 对任意坐标区间 `[minX, maxX] × [minY, maxY]`（含中心起点负坐标与左下角起点），
 *   通过 `toolpathOffsetX = offsetX + (matWidth - w) / 2 - minX` 精确落位到板材内部居中位置。
 */
export function resolveTwinSheetWorkspace(toolpath, source = null, machineLimits = null) {
  const baseXTravel = Number(machineLimits?.x_travel_mm) > 0
    ? Number(machineLimits.x_travel_mm)
    : YISU_V1_PROFILE.xTravelMm;
  const baseYTravel = Number(machineLimits?.y_travel_mm) > 0
    ? Number(machineLimits.y_travel_mm)
    : YISU_V1_PROFILE.yTravelMm;
  const zTravelMm = Number(machineLimits?.z_travel_mm) > 0
    ? Number(machineLimits.z_travel_mm)
    : YISU_V1_PROFILE.zTravelMm;

  const b = toolpath?.bounds || null;
  const minX = Number.isFinite(Number(b?.minX)) ? Number(b.minX) : 0;
  const maxX = Number.isFinite(Number(b?.maxX)) ? Number(b.maxX) : 0;
  const minY = Number.isFinite(Number(b?.minY)) ? Number(b.minY) : 0;
  const maxY = Number.isFinite(Number(b?.maxY)) ? Number(b.maxY) : 0;
  const rawW = Number(b?.widthMm) > 0 ? Number(b.widthMm) : Math.max(0, maxX - minX);
  const rawH = Number(b?.heightMm) > 0 ? Number(b.heightMm) : Math.max(0, maxY - minY);
  const hasGeom = rawW > 0.01 || rawH > 0.01;

  const explicitBoardW = Number(source?.boardWidthMm ?? source?.artifacts?.board_width_mm);
  const explicitBoardH = Number(source?.boardHeightMm ?? source?.artifacts?.board_height_mm);

  // 给真实木板留自然边距（类似原型木牌视觉），但绝不把板子撑出机台有效行程；
  // 若刀路本身大于默认行程，自动扩展示工作区以保持严格 1:1 不变形。
  const idealPad = hasGeom ? clamp(Math.max(rawW, rawH) * 0.14, 5, 11) : 10;
  const fitPadX = baseXTravel > rawW ? Math.min(idealPad, (baseXTravel - rawW) / 2) : 5;
  const fitPadY = baseYTravel > rawH ? Math.min(idealPad, (baseYTravel - rawH) / 2) : 5;

  const naturalMatW = hasGeom ? Math.max(20, rawW + fitPadX * 2) : Math.min(60, baseXTravel);
  const naturalMatH = hasGeom ? Math.max(20, rawH + fitPadY * 2) : Math.min(60, baseYTravel);

  const matWidth = round1(
    Number.isFinite(explicitBoardW) && explicitBoardW >= rawW ? explicitBoardW : naturalMatW,
  );
  const matHeight = round1(
    Number.isFinite(explicitBoardH) && explicitBoardH >= rawH ? explicitBoardH : naturalMatH,
  );
  const xTravelMm = round1(Math.max(baseXTravel, matWidth));
  const yTravelMm = round1(Math.max(baseYTravel, matHeight));

  // 木板居中摆放在工作台面上
  const offsetX = round1(Math.max(0, (xTravelMm - matWidth) / 2));
  const offsetY = round1(Math.max(0, (yTravelMm - matHeight) / 2));

  // 刀路包络精确居中落在木板内（对负坐标中心起点和左下角起点同样成立）
  const innerMarginX = (matWidth - rawW) / 2;
  const innerMarginY = (matHeight - rawH) / 2;
  const toolpathOffsetX = round1(offsetX + innerMarginX - minX);
  const toolpathOffsetY = round1(offsetY + innerMarginY - minY);
  const textOffsetX = round1(toolpathOffsetX - offsetX);
  const textOffsetY = round1(toolpathOffsetY - offsetY);

  const materialName = extractSourceMaterialName(source);
  const thicknessMm = extractSourceThicknessMm(source);
  const originKind = detectToolpathOriginKind(b);

  return {
    modelName: YISU_V1_PROFILE.modelName,
    xTravelMm,
    yTravelMm,
    zTravelMm,
    offsetX,
    offsetY,
    textOffsetX,
    textOffsetY,
    toolpathOffsetX,
    toolpathOffsetY,
    toolpathScaleX: 1,
    toolpathScaleY: 1,
    originKind,
    hasHardwareLimits: Boolean(machineLimits?.from_hardware),
    material: {
      name: materialName,
      widthMm: matWidth,
      heightMm: matHeight,
      thicknessMm,
      autoSize: true,
      offsetX,
      offsetY,
      textOffsetX,
      textOffsetY,
      toolpathOffsetX,
      toolpathOffsetY,
      toolpathScaleX: 1,
      toolpathScaleY: 1,
    },
  };
}

/** 格式化播放时间为简洁时钟（M:SS 或 H:MM:SS），无有效时长时返回 --:--。 */
export function formatTwinClock(seconds) {
  const num = Number(seconds);
  if (!Number.isFinite(num) || num < 0) return "--:--";
  const total = Math.floor(num + 0.0001);
  const hrs = Math.floor(total / 3600);
  const mins = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  const secStr = String(secs).padStart(2, "0");
  if (hrs > 0) {
    return `${hrs}:${String(mins).padStart(2, "0")}:${secStr}`;
  }
  return `${mins}:${secStr}`;
}

/** 判断一条任务源是否处于实时在刻状态。 */
export function isLiveTwinSource(source, streamStatus = "", streamSendResult = null) {
  const effectiveStatus = normalizeWorkflowStatus(streamStatus || source?.status || "");
  const effectiveSend = streamSendResult ?? source?.send_result ?? null;
  if (effectiveStatus === "sending" || effectiveStatus === "running") return true;
  if (effectiveSend?.running === true) return true;
  return false;
}

/**
 * 解析在刻时的实时进度展示：
 * - 绝不拿旧进度冒充实时：`progressUnknown` 为真或缺少有效进度来源时统一写“实时 · 进度未知”；
 * - 有真实百分比或行进度时明确写“实时 · 跟着机器走 · XX%”。
 */
export function resolveTwinLiveProgress({
  toolpath = null,
  sendResult = null,
  telemetry = null,
  progressUnknown = false,
} = {}) {
  if (progressUnknown) {
    return { known: false, percent: null, ratio: null, label: "实时 · 进度未知" };
  }

  // 1. SD 脱机作业优先取控制器上报的 SD 进度百分比
  const sdPct = Number(telemetry?.sd?.percent);
  if (telemetry?.sd?.percent != null && Number.isFinite(sdPct)) {
    const pct = clamp(Math.floor(sdPct), 0, 100);
    return {
      known: true,
      percent: pct,
      ratio: pct / 100,
      label: `实时 · 跟着机器走 · ${pct}%`,
    };
  }

  // 2. 流式下发：需同时具备有效 lines_sent 与 total_lines（> 0）
  const hasLinesSent = sendResult?.lines_sent != null && Number.isFinite(Number(sendResult.lines_sent));
  const totalLines = Number(sendResult?.total_lines) > 0
    ? Number(sendResult.total_lines)
    : Number(toolpath?.totalLines) > 0
      ? Number(toolpath.totalLines)
      : 0;
  if (hasLinesSent && totalLines > 0) {
    const sent = Math.max(0, Number(sendResult.lines_sent));
    const ratio = clamp(sent / totalLines, 0, 1);
    const pct = Math.min(100, Math.floor(ratio * 100));
    return {
      known: true,
      percent: pct,
      ratio,
      label: `实时 · 跟着机器走 · ${pct}%`,
    };
  }

  return { known: false, percent: null, ratio: null, label: "实时 · 进度未知" };
}
