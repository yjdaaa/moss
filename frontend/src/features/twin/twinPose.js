// 数字孪生播放时间轴、单步进度、图层状态、位姿插值与三信号源激光头位姿融合。
import { formatLayerSummaryRows, resolveActiveLayerAtPreparedLine } from "../../shared/engrave/jobSummaryView.js";
import { DEFAULT_POWER_SCALE } from "../../twin/parseGcodeToolpath.js";
import {
  emptyPose,
  resolvePackedPoseAtLine,
  resolvePackedPoseAtProgress,
  resolveRasterPoseAtLine,
  resolveRasterPoseAtProgress,
} from "./twinBinaryPose.js";

function clamp(val, min, max) {
  return Math.min(max, Math.max(min, val));
}

/** 判断任意形态的刀路对象（二进制光栅、紧凑矢量或旧式 segments）是否包含可渲染轨迹。 */
export function hasToolpathGeometry(toolpath) {
  if (!toolpath) return false;
  if (toolpath.raster && toolpath.raster.rows?.count > 0) return true;
  if (toolpath.packed && toolpath.packed.count > 0) return true;
  return Array.isArray(toolpath.segments) && toolpath.segments.length > 0;
}

/** 返回刀路的步进单位总数（光栅为扫描行数，紧凑/旧矢量为轨迹段数）。 */
export function toolpathStepCount(toolpath) {
  if (!toolpath) return 0;
  if (toolpath.raster?.rows?.count > 0) return toolpath.raster.rows.count;
  if (toolpath.packed?.count > 0) return toolpath.packed.count;
  return Array.isArray(toolpath.segments) ? toolpath.segments.length : 0;
}

/**
 * 计算单步前/后步进（`delta = +1 | -1`）后的严格单调目标进度比 `[0, 1]`，
 * 统一兼容光栅行表、紧缩矢量 SoA 与小文件 segments，杜绝在段终点卡死重复。
 */
export function computeStepTargetProgress(toolpath, currentProgress, delta) {
  const totalSteps = toolpathStepCount(toolpath);
  if (totalSteps === 0) return 0;
  const totalSec = Number(toolpath.estimatedSeconds) || 0;
  const totalLen = Number(toolpath.totalLengthMm) || 0;
  const rows = toolpath.raster?.rows?.count > 0 ? toolpath.raster.rows : null;
  const packed = !rows && toolpath.packed?.count > 0 ? toolpath.packed : null;
  const segs = !rows && !packed ? toolpath.segments : null;

  const stepEndRatio = (idx) => {
    if (idx < 0) return 0;
    const i = Math.min(totalSteps - 1, idx);
    if (rows) {
      return totalSec > 0 ? clamp(rows.cumSecEnd[i] / totalSec, 0, 1) : (i + 1) / totalSteps;
    }
    if (packed) {
      if (totalSec > 0) return clamp(packed.cumSec[i] / totalSec, 0, 1);
      if (totalLen > 0) return clamp(packed.cumLen[i] / totalLen, 0, 1);
      return (i + 1) / totalSteps;
    }
    const seg = segs[i];
    if (totalSec > 0) return clamp(seg.cumulativeSeconds / totalSec, 0, 1);
    if (totalLen > 0) return clamp(seg.cumulativeLengthMm / totalLen, 0, 1);
    return (i + 1) / totalSteps;
  };

  const ratio = clamp(Number(currentProgress) || 0, 0, 1);
  // 定位当前已完整越过的最大步索引 curCompletedIdx（-1 表示尚未完成第 0 步）
  let curCompletedIdx = -1;
  if (ratio > 1e-12) {
    let lo = 0;
    let hi = totalSteps - 1;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      if (stepEndRatio(mid) <= ratio + 1e-12) {
        curCompletedIdx = mid;
        lo = mid + 1;
      } else {
        hi = mid - 1;
      }
    }
  }

  let nextIdx;
  if (delta > 0) {
    nextIdx = Math.min(totalSteps - 1, curCompletedIdx + delta);
  } else if (delta < 0) {
    // 若停在某步中间（大于上一步终点），首次 -1 先回到该步起点（即上一步终点）
    const curEnd = stepEndRatio(curCompletedIdx);
    const inMiddleOfNext = curCompletedIdx < totalSteps - 1 && ratio > curEnd + 1e-9;
    nextIdx = inMiddleOfNext
      ? Math.max(-1, curCompletedIdx + delta + 1)
      : Math.max(-1, curCompletedIdx + delta);
  } else {
    return ratio;
  }
  return stepEndRatio(nextIdx);
}

/**
 * 解析数字孪生当前所处的图层、刻法与实时气泵状态：
 * - `driveMode === "job"` 且 workflow 含 `artifacts.layers` 时按已发送准备行数 `lines_sent` 精确定位；
 * - 离线仿真或导入 `.gcode` 时按当前 `pose.lineNumber` 的图层与 M7/M8/M9 模态定位；
 * - 单一层无多图层信息时返回 null。
 */
export function resolveTwinLayerStatus({
  toolpath = null,
  pose = null,
  driveMode = "sim",
  jobSendResult = null,
  workflow = null,
} = {}) {
  const wfLayers = workflow?.artifacts?.layers;
  if (driveMode === "job" && Array.isArray(wfLayers) && wfLayers.length > 0 && jobSendResult?.lines_sent != null) {
    const byPrepared = resolveActiveLayerAtPreparedLine(wfLayers, jobSendResult.lines_sent);
    if (byPrepared) return byPrepared;
  }
  const layers = Array.isArray(toolpath?.layers) && toolpath.layers.length > 0
    ? toolpath.layers
    : formatLayerSummaryRows(wfLayers);
  if (layers.length === 0) return null;
  const totalLines = Number(toolpath?.totalLines) || 0;
  const lineNumber = clamp(Math.floor(Number(pose?.lineNumber) || 0), 0, totalLines);
  let rawIdx = 0;
  if (Number.isInteger(pose?.layerIndex) && pose.layerIndex >= 0) {
    rawIdx = pose.layerIndex;
  } else if (lineNumber > 0 && toolpath?.lineLayerIndex) {
    rawIdx = toolpath.lineLayerIndex[lineNumber];
  }
  const idx = clamp(rawIdx >= 0 ? rawIdx : 0, 0, layers.length - 1);
  const row = layers[idx];
  const liveCoolant = pose?.coolantCommand
    ?? (lineNumber > 0 && Array.isArray(toolpath?.lineCoolant) ? toolpath.lineCoolant[lineNumber] : null);
  const airText = liveCoolant ? `开(${liveCoolant})` : row.airText;
  return {
    ...row,
    airText,
    progressText: `第 ${row.index} / ${layers.length} 层 · ${row.label}（${row.craftLabel}）· 气泵 ${airText}`,
  };
}

/**
 * 格式化秒数为易读工时文字列（如 "8.4 s" 或 "01m 15.2s (75.2 s)"）。
 */
export function formatDurationSeconds(sec) {
  const s = Math.max(0, Number(sec) || 0);
  if (s < 60) {
    return `${s.toFixed(1)} s`;
  }
  const mins = Math.floor(s / 60);
  const rem = s - mins * 60;
  return `${mins}分${rem.toFixed(1)}秒 (${s.toFixed(1)}s)`;
}

/**
 * 根据 G-code 行号（如 JobWorker 的 lines_sent）定位激光头位姿与已完成轨迹段。
 */
export function resolvePoseAtLine(toolpath, lineNumber) {
  if (toolpath?.raster?.rows?.count > 0) {
    return resolveRasterPoseAtLine(toolpath, lineNumber);
  }
  if (toolpath?.packed?.count > 0) {
    return resolvePackedPoseAtLine(toolpath, lineNumber);
  }
  const totalSec = Number(toolpath?.estimatedSeconds) || 0;
  if (!toolpath || !Array.isArray(toolpath.segments) || toolpath.segments.length === 0) {
    return emptyPose(0);
  }

  const clampedLine = clamp(Math.floor(Number(lineNumber) || 0), 0, toolpath.totalLines);
  if (clampedLine <= 0) {
    const first = toolpath.segments[0];
    return {
      x: first.from.x,
      y: first.from.y,
      z: first.from.z,
      laserOn: false,
      power: 0,
      powerRatio: 0,
      feedRate: 0,
      mode: "G0",
      lineNumber: 0,
      completedSegmentCount: 0,
      progressRatio: 0,
      traveledMm: 0,
      elapsedSeconds: 0,
      totalSeconds: totalSec,
      remainingSeconds: totalSec,
      rawLine: "",
    };
  }

  const segIdx = toolpath.lineToSegmentIndex[clampedLine] ?? -1;
  if (segIdx < 0) {
    const first = toolpath.segments[0];
    return {
      x: first.from.x,
      y: first.from.y,
      z: first.from.z,
      laserOn: false,
      power: 0,
      powerRatio: 0,
      feedRate: 0,
      mode: "G0",
      lineNumber: clampedLine,
      completedSegmentCount: 0,
      progressRatio: toolpath.totalLines > 0 ? clampedLine / toolpath.totalLines : 0,
      traveledMm: 0,
      elapsedSeconds: 0,
      totalSeconds: totalSec,
      remainingSeconds: totalSec,
      rawLine: "",
    };
  }

  const seg = toolpath.segments[segIdx];
  const elapsedSec = Number(seg.cumulativeSeconds) || 0;
  return {
    x: seg.to.x,
    y: seg.to.y,
    z: seg.to.z,
    laserOn: seg.laserOn,
    power: seg.power,
    powerRatio: seg.powerRatio,
    feedRate: seg.feedRate,
    mode: seg.mode,
    lineNumber: clampedLine,
    completedSegmentCount: segIdx + 1,
    progressRatio: totalSec > 0
      ? elapsedSec / totalSec
      : toolpath.totalLengthMm > 0
      ? seg.cumulativeLengthMm / toolpath.totalLengthMm
      : 1,
    traveledMm: seg.cumulativeLengthMm,
    elapsedSeconds: elapsedSec,
    totalSeconds: totalSec,
    remainingSeconds: Math.max(0, totalSec - elapsedSec),
    rawLine: seg.rawLine,
  };
}

/**
 * 根据连续时间进度（0..1，严格对应 0..estimatedSeconds 真实加工时间）平滑插值激光头位姿。
 * 每段按其实际进给速度 F（durationSeconds）推进，确保数字孪生雕刻时间与 G-code 真实加工耗时 1:1 一一对应。
 */
export function resolvePoseAtProgress(toolpath, progressRatio) {
  const ratio = clamp(Number(progressRatio) || 0, 0, 1);
  if (toolpath?.raster?.rows?.count > 0) {
    return resolveRasterPoseAtProgress(toolpath, ratio);
  }
  if (toolpath?.packed?.count > 0) {
    return resolvePackedPoseAtProgress(toolpath, ratio);
  }
  if (!toolpath || !Array.isArray(toolpath.segments) || toolpath.segments.length === 0) {
    return resolvePoseAtLine(toolpath, 0);
  }
  const totalSec = Number(toolpath.estimatedSeconds) || 0;
  if (ratio <= 0) {
    return resolvePoseAtLine(toolpath, 0);
  }
  if (ratio >= 1) {
    const last = toolpath.segments[toolpath.segments.length - 1];
    return {
      x: last.to.x,
      y: last.to.y,
      z: last.to.z,
      laserOn: false,
      power: last.power,
      powerRatio: last.powerRatio,
      feedRate: last.feedRate,
      mode: last.mode,
      lineNumber: toolpath.totalLines,
      completedSegmentCount: toolpath.segments.length,
      activeSegmentFraction: 1,
      progressRatio: 1,
      traveledMm: toolpath.totalLengthMm,
      elapsedSeconds: totalSec,
      totalSeconds: totalSec,
      remainingSeconds: 0,
      rawLine: last.rawLine,
    };
  }

  // 严格按物理加工时长 (cumulativeSeconds) 二分查找当前所处轨迹段
  const targetSec = ratio * totalSec;
  let lo = 0;
  let hi = toolpath.segments.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (toolpath.segments[mid].cumulativeSeconds < targetSec) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }

  const seg = toolpath.segments[lo];
  const prevCumulativeSec = lo > 0 ? toolpath.segments[lo - 1].cumulativeSeconds : 0;
  const prevCumulativeLen = lo > 0 ? toolpath.segments[lo - 1].cumulativeLengthMm : 0;
  const segDuration = seg.durationSeconds ?? Math.max(0, seg.cumulativeSeconds - prevCumulativeSec);
  const localSec = Math.max(0, targetSec - prevCumulativeSec);
  const t = segDuration > 1e-9 ? clamp(localSec / segDuration, 0, 1) : 1;
  const traveledMm = prevCumulativeLen + seg.lengthMm * t;

  return {
    x: seg.from.x + (seg.to.x - seg.from.x) * t,
    y: seg.from.y + (seg.to.y - seg.from.y) * t,
    z: seg.from.z + (seg.to.z - seg.from.z) * t,
    laserOn: seg.laserOn,
    power: seg.power,
    powerRatio: seg.powerRatio,
    feedRate: seg.feedRate,
    mode: seg.mode,
    lineNumber: seg.lineNumber,
    completedSegmentCount: lo,
    activeSegmentIndex: lo,
    activeSegmentFraction: t,
    progressRatio: ratio,
    traveledMm,
    elapsedSeconds: targetSec,
    totalSeconds: totalSec,
    remainingSeconds: Math.max(0, totalSec - targetSec),
    rawLine: seg.rawLine,
  };
}

/**
 * 判断位姿是否来自实机硬件真实坐标（MPos/WPos），这类坐标不得再叠加虚拟木牌偏置或缩放。
 * 优先读显式布尔字段 `isDirectHardwareCoord`，兼容未填该字段的旧调用方/测试数据。
 */
export function isDirectHardwarePose(pose) {
  if (typeof pose?.isDirectHardwareCoord === "boolean") {
    return pose.isDirectHardwareCoord;
  }
  return Boolean(pose?.isLiveHardware && String(pose?.sourceLabel || "").includes("坐标"));
}

/**
 * 融合“离线仿真推演 (sim)”、“加工下发同步 (job)”与“实机状态映射 (telemetry)”三种信号源，
 * 输出最终驱动 3D 龙门架、激光头与光斑的状态，绝不编造硬件在线状态。
 */
export function resolveTwinHeadPose({
  driveMode = "sim",
  simPose = null,
  jobPose = null,
  telemetry = null,
  jobRunning = false,
}) {
  const base = (driveMode === "job" && jobPose) ? jobPose : (simPose || jobPose || {
    x: 0,
    y: 0,
    z: 0,
    laserOn: false,
    power: 0,
    powerRatio: 0,
    feedRate: 0,
    mode: "G0",
    lineNumber: 0,
    completedSegmentCount: 0,
    progressRatio: 0,
    traveledMm: 0,
    rawLine: "",
  });

  if (driveMode === "telemetry" && telemetry?.online) {
    const pos = telemetry.wpos || telemetry.mpos || { x: base.x, y: base.y, z: base.z };
    const spindle = telemetry.fs?.spindlePower ?? 0;
    const feed = telemetry.fs?.feedRate ?? 0;
    const isRunningState = telemetry.baseState === "Run";
    const laserOn = isRunningState && spindle > 0;
    return {
      ...base,
      x: pos.x,
      y: pos.y,
      z: pos.z ?? 0,
      laserOn,
      power: spindle,
      powerRatio: clamp(spindle / DEFAULT_POWER_SCALE, 0, 1),
      feedRate: feed,
      sourceLabel: "控制器实机坐标 (MPos/WPos)",
      isLiveHardware: true,
      isDirectHardwareCoord: true,
    };
  }

  if (driveMode === "job") {
    if (jobRunning && telemetry?.online && (telemetry.wpos || telemetry.mpos)) {
      const pos = telemetry.wpos || telemetry.mpos;
      const spindle = telemetry.fs?.spindlePower ?? base.power ?? 0;
      const feed = telemetry.fs?.feedRate || base.feedRate || 0;
      const isRunningState = telemetry.baseState === "Run";
      return {
        ...base,
        x: pos.x,
        y: pos.y,
        z: pos.z ?? base.z ?? 0,
        laserOn: Boolean((isRunningState && spindle > 0) || base.laserOn),
        power: spindle,
        powerRatio: clamp(spindle / DEFAULT_POWER_SCALE, 0, 1),
        feedRate: feed,
        sourceLabel: "加工同步 + 实机实时坐标",
        isLiveHardware: true,
        isDirectHardwareCoord: true,
      };
    }
    return {
      ...base,
      laserOn: Boolean(jobRunning && base.laserOn),
      sourceLabel: jobRunning ? "加工下发实时同步" : "任务记录断点行映射",
      isLiveHardware: Boolean(jobRunning),
      isDirectHardwareCoord: false,
    };
  }

  return {
    ...base,
    sourceLabel: "离线 G-code 刀路推演",
    isLiveHardware: false,
    isDirectHardwareCoord: false,
  };
}
