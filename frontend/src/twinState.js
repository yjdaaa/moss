import { connectedTargetMismatch, connectionTargetKey, describeConnectedTargetKey } from "./deviceConnection.js";
import { estopTargetArgs, visibleEstopContext } from "./globalEstop.js";
import { formatLayerSummaryRows, resolveActiveLayerAtPreparedLine } from "./jobSummaryView.js";
import {
  TWIN_ARC_POINT_BUDGET,
  parseGcodeCompact,
  tessellateTwinArc,
} from "./twin/twinBundle.js";
// 数字孪生核心纯逻辑：
// 1. G-code 刀路解析（模态跟踪 G0/G1/G90/G91/M3/M4/M5/F/S、三维线段、包络、行号索引与连续进度插值）
// 2. GRBL / FluidNC <State|MPos|WPos|Bf|FS|Pn|Ov|SD> 实时遥测报文解析
// 3. 机台物理空间包络与“离线仿真 / 下发同步 / 实机遥测”位姿融合

const DEFAULT_TRAVEL_RATE_MM_MIN = 3000;
const DEFAULT_FEED_RATE_MM_MIN = 1200;
const DEFAULT_POWER_SCALE = 1000;

const PIN_DEFINITIONS = {
  E: { label: "急停按钮 (E)", blocking: true },
  F: { label: "故障输入 (F)", blocking: true },
  D: { label: "安全门 (D)", blocking: true },
  X: { label: "X 轴限位 (X)", blocking: false },
  Y: { label: "Y 轴限位 (Y)", blocking: false },
  Z: { label: "Z 轴限位 (Z)", blocking: false },
  P: { label: "对刀探针 (P)", blocking: false },
  H: { label: "进给保持 (H)", blocking: false },
  R: { label: "软复位 (R)", blocking: false },
  S: { label: "循环启动 (S)", blocking: false },
};

const STATE_META = {
  Idle: { label: "空闲就绪 (Idle)", tone: "ok" },
  Run: { label: "加工运行 (Run)", tone: "info" },
  Jog: { label: "点动移轴 (Jog)", tone: "info" },
  Home: { label: "回零寻位 (Home)", tone: "info" },
  Hold: { label: "暂停保持 (Hold)", tone: "warn" },
  Door: { label: "安全门开 (Door)", tone: "bad" },
  Alarm: { label: "报警锁定 (Alarm)", tone: "bad" },
  Check: { label: "校验模式 (Check)", tone: "info" },
  Sleep: { label: "休眠态 (Sleep)", tone: "off" },
};

function clamp(val, min, max) {
  return Math.min(max, Math.max(min, val));
}

function stripGcodeComment(line) {
  if (!line) return "";
  const src = String(line);
  let out = "";
  let inParen = false;
  for (let i = 0; i < src.length; i++) {
    const ch = src.charCodeAt(i);
    if (!inParen) {
      if (ch === 59) break; // ';'
      if (ch === 40) {
        inParen = true;
      } else {
        out += src[i];
      }
    } else if (ch === 41) {
      inParen = false;
    }
  }
  return out.trim();
}

/**
 * 按固件同口径解析单行 G-code 中的字母-数值对（去括号/分号注释、去空白，不支持科学计数法，数字里的 `e` 按新字母词处理）。
 */
export function parseGcodeWords(rawLine) {
  const cleaned = stripGcodeComment(rawLine);
  if (!cleaned) {
    return [];
  }
  // 行首的非 ASCII 空白已被 stripGcodeComment 的 trim() 去掉；行中间的（如全角空格）与后端 for_each_firmware_word
  // 同口径不当空白，留在原处让紧挨的字地址读不到数字而作废（`X\u300020` 里的 X 作废）
  let compact = "";
  for (let i = 0; i < cleaned.length; i++) {
    if (cleaned.charCodeAt(i) > 32) {
      compact += cleaned[i];
    }
  }
  if (!compact || compact.startsWith("$") || compact.startsWith("%") || compact.startsWith("[")) {
    return [];
  }
  const words = [];
  const regex = /([A-Za-z])([+-]?(?:\d+\.?\d*|\.\d+))/g;
  let match;
  while ((match = regex.exec(compact)) !== null) {
    const letter = match[1].toUpperCase();
    const value = Number(match[2]);
    if (Number.isFinite(value)) {
      words.push({ letter, value });
    }
  }
  return words;
}

const LAYER_COMMENT_RE = /^;\s*LAYER\s+(\d+)\/(\d+)\s+(image|engrave|cut)\b(.*)$/i;

function parseLayerCommentHeader(rawLine, powerScale) {
  const trimmed = String(rawLine || "").trim();
  const m = LAYER_COMMENT_RE.exec(trimmed);
  if (!m) return null;
  const index = Number(m[1]);
  const kind = m[3].toLowerCase();
  const tail = m[4] || "";
  const powerMatch = /\bpower=(\d+)(?:\/(\d+))?/i.exec(tail);
  const feedMatch = /\bfeed=(\d+)/i.exec(tail);
  const passesMatch = /\bpasses=(\d+)/i.exec(tail);
  const airMatch = /\bair=(M7|M8|off)\b/i.exec(tail);
  const rawAir = airMatch ? airMatch[1].toUpperCase() : "OFF";
  return {
    index,
    kind,
    mode: kind === "image" ? "raster" : kind === "cut" ? "cut" : "vector",
    power: powerMatch ? Number(powerMatch[1]) : null,
    power_scale: powerMatch && powerMatch[2] ? Number(powerMatch[2]) : powerScale,
    feed_rate: feedMatch ? Number(feedMatch[1]) : null,
    passes: passesMatch ? Number(passesMatch[1]) : 1,
    air: rawAir === "M7" || rawAir === "M8",
    air_command: rawAir === "M7" || rawAir === "M8" ? rawAir : null,
  };
}

const COMPACT_TEXT_THRESHOLD_CHARS = 256 * 1024;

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
 * 将完整 G-code 文本解析为可用于 3D 渲染、行号同步与时间轴回放的轨迹结构。
 * 大文件（≥256 KB）自动走零正则紧缩解析器并在纯水平光栅时折叠为位图掩码，免数百万 JS 对象与 GB 级堆分配。
 */
export function parseGcodeToolpath(gcodeText, options = {}) {
  if (typeof gcodeText === "string" && (options.compactOnly || gcodeText.length >= COMPACT_TEXT_THRESHOLD_CHARS)) {
    return parseGcodeCompact(gcodeText, options);
  }
  const powerScale = Number(options.powerScale) > 0 ? Number(options.powerScale) : DEFAULT_POWER_SCALE;
  const rawLines = typeof gcodeText === "string" && gcodeText.length > 0
    ? gcodeText.replace(/\r\n/g, "\n").split("\n")
    : [];

  let distanceAbs = true; // G90 absolute | G91 relative
  let unit = 1; // G21=1.0, G20=25.4
  let motion = 0; // 0=G0, 1=G1, 2=G2, 3=G3
  let xyPlane = true; // G17=true, G18/G19=false
  const arcBudget = { remaining: TWIN_ARC_POINT_BUDGET };
  let spindle = 0; // 0=M5 off, 3=M3, 4=M4
  let coolantCommand = null; // "M7" | "M8" | null
  let usesAirAssist = false;
  let currentPower = 0;
  let currentFeed = DEFAULT_FEED_RATE_MM_MIN;
  let x = 0;
  let y = 0;
  let z = 0;
  let ox = 0;
  let oy = 0;
  let oz = 0;

  const metaLayers = formatLayerSummaryRows(options.layers);
  const commentLayersRaw = [];
  let activeCommentLayerIdx = -1;
  let preparedIndex = 0;

  const segments = [];
  const lineToSegmentIndex = new Int32Array(rawLines.length + 1);
  lineToSegmentIndex.fill(-1);
  const lineLayerIndex = new Int32Array(rawLines.length + 1);
  lineLayerIndex.fill(-1);
  const lineCoolant = new Array(rawLines.length + 1).fill(null);

  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  let minZ = Infinity;
  let maxZ = -Infinity;

  let totalLengthMm = 0;
  let rapidLengthMm = 0;
  let cutLengthMm = 0;
  let totalSeconds = 0;
  let cutSeconds = 0;
  let rapidSeconds = 0;
  let laserLineCount = 0;

  const touchPoint = (px, py, pz) => {
    if (px < minX) minX = px;
    if (px > maxX) maxX = px;
    if (py < minY) minY = py;
    if (py > maxY) maxY = py;
    if (pz < minZ) minZ = pz;
    if (pz > maxZ) maxZ = pz;
  };

  for (let i = 0; i < rawLines.length; i++) {
    const lineNumber = i + 1;
    const commentLayer = commentLayersRaw.length < 15
      ? parseLayerCommentHeader(rawLines[i], powerScale)
      : null;
    if (commentLayer) {
      commentLayersRaw.push(commentLayer);
      activeCommentLayerIdx = commentLayersRaw.length - 1;
    }
    const stripped = stripGcodeComment(rawLines[i]);
    const currentPreparedIdx = stripped ? preparedIndex : -1;
    if (stripped) {
      preparedIndex += 1;
    }
    if (metaLayers.length > 0) {
      if (currentPreparedIdx >= 0) {
        const foundIdx = metaLayers.findIndex(
          (row) => row.startLine !== null && row.endLine !== null && currentPreparedIdx >= row.startLine && currentPreparedIdx < row.endLine,
        );
        if (foundIdx >= 0) {
          lineLayerIndex[lineNumber] = foundIdx;
        } else if (metaLayers[0].startLine !== null && currentPreparedIdx < metaLayers[0].startLine) {
          lineLayerIndex[lineNumber] = 0;
        } else {
          lineLayerIndex[lineNumber] = metaLayers.length - 1;
        }
      } else {
        lineLayerIndex[lineNumber] = activeCommentLayerIdx >= 0
          ? Math.min(activeCommentLayerIdx, metaLayers.length - 1)
          : lineNumber > 1 && lineLayerIndex[lineNumber - 1] >= 0
            ? lineLayerIndex[lineNumber - 1]
            : 0;
      }
    } else if (activeCommentLayerIdx >= 0) {
      lineLayerIndex[lineNumber] = activeCommentLayerIdx;
    }

    const words = parseGcodeWords(rawLines[i]);
    if (words.length === 0) {
      lineCoolant[lineNumber] = coolantCommand;
      lineToSegmentIndex[lineNumber] = segments.length - 1;
      continue;
    }

    let isG92 = false;
    let isG92Reset = false;
    let hasG20 = false;
    let hasG21 = false;
    let wordF = null;
    let wordX = null;
    let wordY = null;
    let wordZ = null;
    let wordI = null;
    let wordJ = null;
    let wordR = null;

    for (const { letter, value } of words) {
      if (letter === "G") {
        const code = Math.round(value);
        if (Math.abs(value - code) < 1e-9) {
          if (code >= 0 && code <= 3) motion = code;
          else if (code === 17) xyPlane = true;
          else if (code === 18 || code === 19) xyPlane = false;
          else if (code === 20) hasG20 = true;
          else if (code === 21) hasG21 = true;
          else if (code === 90) distanceAbs = true;
          else if (code === 91) distanceAbs = false;
          else if (code === 92) isG92 = true;
        } else {
          const tenths = Math.round(value * 10);
          if (Math.abs(value * 10 - tenths) < 1e-6 && (tenths === 921 || tenths === 922)) {
            isG92Reset = true;
          }
        }
      } else if (letter === "M") {
        const code = Math.round(value);
        if (Math.abs(value - code) < 1e-9) {
          if (code === 3) {
            spindle = 3;
          } else if (code === 4) {
            spindle = 4;
          } else if (code === 5) {
            spindle = 0;
          } else if (code === 2 || code === 30) {
            spindle = 0;
            currentPower = 0;
            coolantCommand = null;
          } else if (code === 7) {
            coolantCommand = "M7";
            usesAirAssist = true;
          } else if (code === 8) {
            coolantCommand = "M8";
            usesAirAssist = true;
          } else if (code === 9) {
            coolantCommand = null;
          }
        }
      } else if (letter === "S") {
        currentPower = Math.max(0, value);
      } else if (letter === "F") {
        if (value > 0) wordF = value;
      } else if (letter === "X") {
        wordX = value;
      } else if (letter === "Y") {
        wordY = value;
      } else if (letter === "Z") {
        wordZ = value;
      } else if (letter === "I") {
        wordI = value;
      } else if (letter === "J") {
        wordJ = value;
      } else if (letter === "R") {
        wordR = value;
      }
    }

    if (hasG20) unit = 25.4;
    if (hasG21) unit = 1;
    if (wordF !== null) currentFeed = wordF * unit;

    if (isG92Reset) {
      ox = 0;
      oy = 0;
      oz = 0;
      lineCoolant[lineNumber] = coolantCommand;
      lineToSegmentIndex[lineNumber] = segments.length - 1;
      continue;
    }

    if (isG92) {
      if (wordX !== null) ox = x - wordX * unit;
      if (wordY !== null) oy = y - wordY * unit;
      if (wordZ !== null) oz = z - wordZ * unit;
      if (wordX === null && wordY === null && wordZ === null) {
        ox = x;
        oy = y;
        oz = z;
      }
      lineCoolant[lineNumber] = coolantCommand;
      lineToSegmentIndex[lineNumber] = segments.length - 1;
      continue;
    }

    const endX = wordX !== null ? (distanceAbs ? ox + wordX * unit : x + wordX * unit) : x;
    const endY = wordY !== null ? (distanceAbs ? oy + wordY * unit : y + wordY * unit) : y;
    const endZ = wordZ !== null ? (distanceAbs ? oz + wordZ * unit : z + wordZ * unit) : z;
    const isArc = motion === 2 || motion === 3;
    const motionG1 = motion !== 0;
    const arcWithoutEnd = isArc && (wordI !== null || wordJ !== null);

    if (wordX !== null || wordY !== null || wordZ !== null || arcWithoutEnd) {
      const waypoints = isArc && xyPlane
        ? tessellateTwinArc(
            x,
            y,
            endX,
            endY,
            motion === 3,
            wordR !== null ? wordR * unit : null,
            (wordI !== null ? wordI : 0) * unit,
            (wordJ !== null ? wordJ : 0) * unit,
            arcBudget,
          )
        : null;
      const segCount = waypoints ? waypoints.length : 1;
      const startZ = z;
      const rawStripped = stripGcodeComment(rawLines[i]);
      const modeLabel = motionG1 ? "G1" : "G0";
      let countedLine = false;

      for (let k = 0; k < segCount; k++) {
        const nextX = waypoints ? waypoints[k][0] : endX;
        const nextY = waypoints ? waypoints[k][1] : endY;
        const nextZ = k + 1 === segCount
          ? endZ
          : startZ + ((endZ - startZ) * (k + 1)) / segCount;
        const dx = nextX - x;
        const dy = nextY - y;
        const dz = nextZ - z;
        const lengthMm = Math.hypot(dx, dy, dz);
        if (lengthMm > 1e-6) {
          const isCut = currentPower > 0 && (spindle === 3 || (spindle === 4 && motionG1));
          const effectivePower = isCut ? currentPower : 0;
          const powerRatio = isCut ? clamp(effectivePower / powerScale, 0, 1) : 0;
          const effectiveFeed = motionG1 ? currentFeed : DEFAULT_TRAVEL_RATE_MM_MIN;
          const durationSeconds = lengthMm / (Math.max(1, effectiveFeed) / 60);

          touchPoint(x, y, z);
          touchPoint(nextX, nextY, nextZ);

          totalLengthMm += lengthMm;
          if (isCut) {
            cutLengthMm += lengthMm;
            cutSeconds += durationSeconds;
            if (!countedLine) {
              laserLineCount += 1;
              countedLine = true;
            }
          } else {
            rapidLengthMm += lengthMm;
            rapidSeconds += durationSeconds;
          }
          totalSeconds += durationSeconds;

          segments.push({
            index: segments.length,
            lineNumber,
            mode: modeLabel,
            from: { x, y, z },
            to: { x: nextX, y: nextY, z: nextZ },
            lengthMm,
            durationSeconds,
            laserOn: isCut,
            power: effectivePower,
            powerRatio,
            feedRate: effectiveFeed,
            layerIndex: lineLayerIndex[lineNumber],
            coolantCommand,
            cumulativeLengthMm: totalLengthMm,
            cumulativeSeconds: totalSeconds,
            rawLine: rawStripped,
          });
        }
        x = nextX;
        y = nextY;
        z = nextZ;
      }
      x = endX;
      y = endY;
      z = endZ;
    }

    lineCoolant[lineNumber] = coolantCommand;
    lineToSegmentIndex[lineNumber] = segments.length - 1;
  }

  const hasBounds = Number.isFinite(minX) && Number.isFinite(maxX);
  const bounds = hasBounds
    ? {
        minX,
        maxX,
        minY,
        maxY,
        minZ,
        maxZ,
        widthMm: Math.max(0, maxX - minX),
        heightMm: Math.max(0, maxY - minY),
      }
    : {
        minX: 0,
        maxX: 0,
        minY: 0,
        maxY: 0,
        minZ: 0,
        maxZ: 0,
        widthMm: 0,
        heightMm: 0,
      };

  const resolvedLayers = metaLayers.length > 0
    ? metaLayers
    : formatLayerSummaryRows(commentLayersRaw);

  return {
    totalLines: rawLines.length,
    laserLineCount,
    segments,
    lineToSegmentIndex,
    lineLayerIndex,
    lineCoolant,
    layers: resolvedLayers,
    usesAirAssist,
    bounds,
    totalLengthMm,
    rapidLengthMm,
    cutLengthMm,
    estimatedSeconds: totalSeconds,
    cutSeconds,
    rapidSeconds,
    powerScale,
  };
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

function emptyPose(totalSec = 0) {
  return {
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
    elapsedSeconds: 0,
    totalSeconds: totalSec,
    remainingSeconds: totalSec,
    rawLine: "",
  };
}

function sampleRasterPixelPower(raster, xMm, gridRow) {
  if (!raster || !raster.maskU8 || gridRow < 0 || gridRow >= raster.height || raster.pixelSizeMm <= 0) {
    return 0;
  }
  const col = Math.floor((xMm - raster.originXMm) / raster.pixelSizeMm);
  if (col < 0 || col >= raster.width) return 0;
  return raster.maskU8[gridRow * raster.width + col] / 255;
}

function decodeCoolantFromFlags(fl) {
  const c = (fl >>> 2) & 3;
  return c === 1 ? "M7" : c === 2 ? "M8" : null;
}

function decodeLayerFromFlags(fl) {
  const n = (fl >>> 4) & 15;
  return n === 15 ? -1 : n;
}

function resolveRasterPoseAtProgress(toolpath, ratio) {
  const r = toolpath.raster;
  const rows = r.rows;
  const n = rows.count;
  const totalSec = Number(toolpath.estimatedSeconds) || 0;
  const powerScale = Number(toolpath.powerScale) || DEFAULT_POWER_SCALE;
  if (n === 0) return emptyPose(totalSec);
  if (ratio <= 0) {
    return {
      ...emptyPose(totalSec),
      x: rows.xStartMm[0],
      y: rows.yMm[0],
      rasterRowIndex: -1,
      rasterGridRow: -1,
      rasterHeadU: 0,
      rasterRowReversed: false,
      rasterAllDone: false,
    };
  }
  if (ratio >= 1) {
    const last = n - 1;
    return {
      x: rows.xEndMm[last],
      y: rows.yMm[last],
      z: 0,
      laserOn: false,
      power: 0,
      powerRatio: 0,
      feedRate: r.feedRate,
      mode: "G1",
      lineNumber: toolpath.totalLines,
      completedSegmentCount: n,
      activeSegmentFraction: 1,
      progressRatio: 1,
      traveledMm: toolpath.totalLengthMm,
      elapsedSeconds: totalSec,
      totalSeconds: totalSec,
      remainingSeconds: 0,
      rawLine: "",
      rasterRowIndex: last,
      rasterGridRow: rows.gridRow[last],
      rasterHeadU: rows.reverse[last] ? 0 : 1,
      rasterRowReversed: Boolean(rows.reverse[last]),
      rasterAllDone: true,
    };
  }

  const targetSec = ratio * totalSec;
  let lo = 0;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (rows.cumSecEnd[mid] < targetSec) lo = mid + 1;
    else hi = mid;
  }

  const rowsPerPass = r.passes > 1 ? Math.ceil(n / r.passes) : n;
  const allDone = r.passes > 1 && lo >= rowsPerPass;

  if (targetSec < rows.cumSecStart[lo]) {
    const prevX = lo > 0 ? rows.xEndMm[lo - 1] : 0;
    const prevY = lo > 0 ? rows.yMm[lo - 1] : 0;
    const prevSec = lo > 0 ? rows.cumSecEnd[lo - 1] : 0;
    const dt = Math.max(1e-9, rows.cumSecStart[lo] - prevSec);
    const t = clamp((targetSec - prevSec) / dt, 0, 1);
    const x = prevX + (rows.xStartMm[lo] - prevX) * t;
    const y = prevY + (rows.yMm[lo] - prevY) * t;
    const prevGridRow = lo > 0 ? rows.gridRow[lo - 1] : -1;
    const prevRev = lo > 0 ? Boolean(rows.reverse[lo - 1]) : false;
    return {
      x,
      y,
      z: 0,
      laserOn: false,
      power: 0,
      powerRatio: 0,
      feedRate: DEFAULT_TRAVEL_RATE_MM_MIN,
      mode: "G0",
      lineNumber: rows.lineStart[lo],
      completedSegmentCount: lo,
      activeSegmentFraction: 0,
      progressRatio: ratio,
      traveledMm: toolpath.totalLengthMm * ratio,
      elapsedSeconds: targetSec,
      totalSeconds: totalSec,
      remainingSeconds: Math.max(0, totalSec - targetSec),
      rawLine: `G0 X${x.toFixed(3)} Y${y.toFixed(3)}`,
      rasterRowIndex: lo - 1,
      rasterGridRow: prevGridRow,
      rasterHeadU: prevRev ? 0 : 1,
      rasterRowReversed: prevRev,
      rasterAllDone: allDone,
    };
  }

  const rowDur = Math.max(1e-9, rows.cumSecEnd[lo] - rows.cumSecStart[lo]);
  const t = clamp((targetSec - rows.cumSecStart[lo]) / rowDur, 0, 1);
  const x = rows.xStartMm[lo] + (rows.xEndMm[lo] - rows.xStartMm[lo]) * t;
  const y = rows.yMm[lo];
  const gr = rows.gridRow[lo];
  const rev = Boolean(rows.reverse[lo]);
  const headU = r.widthMm > 1e-6 ? clamp((x - r.originXMm) / r.widthMm, 0, 1) : 0;
  const pxPower = sampleRasterPixelPower(r, x, gr);
  const lineNumber = Math.round(rows.lineStart[lo] + (rows.lineEnd[lo] - rows.lineStart[lo]) * t);
  return {
    x,
    y,
    z: 0,
    laserOn: pxPower > 0,
    power: pxPower * powerScale,
    powerRatio: pxPower,
    feedRate: r.feedRate,
    mode: "G1",
    lineNumber,
    completedSegmentCount: lo,
    activeSegmentIndex: lo,
    activeSegmentFraction: t,
    progressRatio: ratio,
    traveledMm: toolpath.totalLengthMm * ratio,
    elapsedSeconds: targetSec,
    totalSeconds: totalSec,
    remainingSeconds: Math.max(0, totalSec - targetSec),
    rawLine: pxPower > 0
      ? `G1 X${x.toFixed(3)} Y${y.toFixed(3)} S${Math.round(pxPower * powerScale)} F${Math.round(r.feedRate)}`
      : `G1 X${x.toFixed(3)} Y${y.toFixed(3)} S0`,
    rasterRowIndex: lo,
    rasterGridRow: gr,
    rasterHeadU: headU,
    rasterRowReversed: rev,
    rasterAllDone: allDone,
  };
}

function resolveRasterPoseAtLine(toolpath, lineNumber) {
  const r = toolpath.raster;
  const rows = r.rows;
  const n = rows.count;
  const totalSec = Number(toolpath.estimatedSeconds) || 0;
  const powerScale = Number(toolpath.powerScale) || DEFAULT_POWER_SCALE;
  if (n === 0) return emptyPose(totalSec);
  const clampedLine = clamp(Math.floor(Number(lineNumber) || 0), 0, toolpath.totalLines);
  if (clampedLine <= 0 || clampedLine < rows.lineStart[0]) {
    return {
      ...resolveRasterPoseAtProgress(toolpath, 0),
      lineNumber: clampedLine,
    };
  }
  if (clampedLine >= rows.lineEnd[n - 1]) {
    return {
      ...resolveRasterPoseAtProgress(toolpath, 1),
      lineNumber: clampedLine,
    };
  }
  let lo = 0;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (rows.lineEnd[mid] < clampedLine) lo = mid + 1;
    else hi = mid;
  }
  const span = Math.max(1, rows.lineEnd[lo] - rows.lineStart[lo]);
  const t = clamp((clampedLine - rows.lineStart[lo]) / span, 0, 1);
  const x = rows.xStartMm[lo] + (rows.xEndMm[lo] - rows.xStartMm[lo]) * t;
  const y = rows.yMm[lo];
  const gr = rows.gridRow[lo];
  const rev = Boolean(rows.reverse[lo]);
  const headU = r.widthMm > 1e-6 ? clamp((x - r.originXMm) / r.widthMm, 0, 1) : 0;
  const pxPower = sampleRasterPixelPower(r, x, gr);
  const elapsedSec = rows.cumSecStart[lo] + (rows.cumSecEnd[lo] - rows.cumSecStart[lo]) * t;
  const ratio = totalSec > 0 ? clamp(elapsedSec / totalSec, 0, 1) : lo / Math.max(1, n);
  const rowsPerPass = r.passes > 1 ? Math.ceil(n / r.passes) : n;
  return {
    x,
    y,
    z: 0,
    laserOn: pxPower > 0,
    power: pxPower * powerScale,
    powerRatio: pxPower,
    feedRate: r.feedRate,
    mode: "G1",
    lineNumber: clampedLine,
    completedSegmentCount: lo + 1,
    activeSegmentIndex: lo,
    activeSegmentFraction: t,
    progressRatio: ratio,
    traveledMm: toolpath.totalLengthMm * ratio,
    elapsedSeconds: elapsedSec,
    totalSeconds: totalSec,
    remainingSeconds: Math.max(0, totalSec - elapsedSec),
    rawLine: pxPower > 0
      ? `G1 X${x.toFixed(3)} Y${y.toFixed(3)} S${Math.round(pxPower * powerScale)} F${Math.round(r.feedRate)}`
      : `G1 X${x.toFixed(3)} Y${y.toFixed(3)} S0`,
    rasterRowIndex: lo,
    rasterGridRow: gr,
    rasterHeadU: headU,
    rasterRowReversed: rev,
    rasterAllDone: r.passes > 1 && lo >= rowsPerPass,
  };
}

function resolvePackedPoseAtProgress(toolpath, ratio) {
  const p = toolpath.packed;
  const n = p.count;
  const totalSec = Number(toolpath.estimatedSeconds) || 0;
  const powerScale = Number(toolpath.powerScale) || DEFAULT_POWER_SCALE;
  if (n === 0) return emptyPose(totalSec);
  if (ratio <= 0) {
    return {
      ...emptyPose(totalSec),
      x: p.endpoints[0],
      y: p.endpoints[1],
      z: p.endpoints[2],
    };
  }
  if (ratio >= 1) {
    const last = n - 1;
    const b6 = last * 6;
    const fl = p.flagsU8[last];
    const pr = p.powerU8[last] / 255;
    return {
      x: p.endpoints[b6 + 3],
      y: p.endpoints[b6 + 4],
      z: p.endpoints[b6 + 5],
      laserOn: false,
      power: pr * powerScale,
      powerRatio: pr,
      feedRate: p.feedRate[last],
      mode: (fl & 2) !== 0 ? "G1" : "G0",
      lineNumber: toolpath.totalLines,
      completedSegmentCount: n,
      activeSegmentFraction: 1,
      progressRatio: 1,
      traveledMm: toolpath.totalLengthMm,
      elapsedSeconds: totalSec,
      totalSeconds: totalSec,
      remainingSeconds: 0,
      layerIndex: decodeLayerFromFlags(fl),
      coolantCommand: decodeCoolantFromFlags(fl),
      rawLine: "",
    };
  }

  const targetSec = ratio * totalSec;
  let lo = 0;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (p.cumSec[mid] < targetSec) lo = mid + 1;
    else hi = mid;
  }

  const prevSec = lo > 0 ? p.cumSec[lo - 1] : 0;
  const prevLen = lo > 0 ? p.cumLen[lo - 1] : 0;
  const segDur = Math.max(0, p.cumSec[lo] - prevSec);
  const segLen = Math.max(0, p.cumLen[lo] - prevLen);
  const t = segDur > 1e-9 ? clamp((targetSec - prevSec) / segDur, 0, 1) : 1;
  const b6 = lo * 6;
  const fl = p.flagsU8[lo];
  const isCut = (fl & 1) !== 0;
  const pr = isCut ? p.powerU8[lo] / 255 : 0;
  const px = p.endpoints[b6] + (p.endpoints[b6 + 3] - p.endpoints[b6]) * t;
  const py = p.endpoints[b6 + 1] + (p.endpoints[b6 + 4] - p.endpoints[b6 + 1]) * t;
  const pz = p.endpoints[b6 + 2] + (p.endpoints[b6 + 5] - p.endpoints[b6 + 2]) * t;
  const modeStr = (fl & 2) !== 0 ? "G1" : "G0";
  const powerVal = pr * powerScale;
  return {
    x: px,
    y: py,
    z: pz,
    laserOn: isCut,
    power: powerVal,
    powerRatio: pr,
    feedRate: p.feedRate[lo],
    mode: modeStr,
    lineNumber: p.lineNum[lo],
    completedSegmentCount: lo,
    activeSegmentIndex: lo,
    activeSegmentFraction: t,
    progressRatio: ratio,
    traveledMm: prevLen + segLen * t,
    elapsedSeconds: targetSec,
    totalSeconds: totalSec,
    remainingSeconds: Math.max(0, totalSec - targetSec),
    layerIndex: decodeLayerFromFlags(fl),
    coolantCommand: decodeCoolantFromFlags(fl),
    rawLine: isCut
      ? `${modeStr} X${px.toFixed(3)} Y${py.toFixed(3)} S${Math.round(powerVal)} F${Math.round(p.feedRate[lo])}`
      : `${modeStr} X${px.toFixed(3)} Y${py.toFixed(3)}`,
  };
}

function resolvePackedPoseAtLine(toolpath, lineNumber) {
  const p = toolpath.packed;
  const n = p.count;
  const totalSec = Number(toolpath.estimatedSeconds) || 0;
  const powerScale = Number(toolpath.powerScale) || DEFAULT_POWER_SCALE;
  if (n === 0) return emptyPose(totalSec);
  const clampedLine = clamp(Math.floor(Number(lineNumber) || 0), 0, toolpath.totalLines);
  if (clampedLine <= 0 || clampedLine < p.lineNum[0]) {
    return {
      ...emptyPose(totalSec),
      x: p.endpoints[0],
      y: p.endpoints[1],
      z: p.endpoints[2],
      lineNumber: clampedLine,
      progressRatio: toolpath.totalLines > 0 ? clampedLine / toolpath.totalLines : 0,
    };
  }
  // 找最后一个 lineNum[idx] <= clampedLine 的段
  let lo = 0;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (p.lineNum[mid] <= clampedLine) lo = mid;
    else hi = mid - 1;
  }
  const b6 = lo * 6;
  const fl = p.flagsU8[lo];
  const isCut = (fl & 1) !== 0;
  const pr = isCut ? p.powerU8[lo] / 255 : 0;
  const elapsedSec = p.cumSec[lo];
  const px = p.endpoints[b6 + 3];
  const py = p.endpoints[b6 + 4];
  const pz = p.endpoints[b6 + 5];
  const modeStr = (fl & 2) !== 0 ? "G1" : "G0";
  const powerVal = pr * powerScale;
  return {
    x: px,
    y: py,
    z: pz,
    laserOn: isCut,
    power: powerVal,
    powerRatio: pr,
    feedRate: p.feedRate[lo],
    mode: modeStr,
    lineNumber: clampedLine,
    completedSegmentCount: lo + 1,
    progressRatio: totalSec > 0
      ? elapsedSec / totalSec
      : toolpath.totalLengthMm > 0
        ? p.cumLen[lo] / toolpath.totalLengthMm
        : 1,
    traveledMm: p.cumLen[lo],
    elapsedSeconds: elapsedSec,
    totalSeconds: totalSec,
    remainingSeconds: Math.max(0, totalSec - elapsedSec),
    layerIndex: decodeLayerFromFlags(fl),
    coolantCommand: decodeCoolantFromFlags(fl),
    rawLine: isCut
      ? `${modeStr} X${px.toFixed(3)} Y${py.toFixed(3)} S${Math.round(powerVal)} F${Math.round(p.feedRate[lo])}`
      : `${modeStr} X${px.toFixed(3)} Y${py.toFixed(3)}`,
  };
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

function parseTriplet(str) {
  if (!str) return null;
  const parts = str.split(",").map((s) => Number(s.trim()));
  if (parts.length < 2 || !Number.isFinite(parts[0]) || !Number.isFinite(parts[1])) {
    return null;
  }
  return {
    x: parts[0],
    y: parts[1],
    z: Number.isFinite(parts[2]) ? parts[2] : 0,
  };
}

/**
 * 解析 GRBL / FluidNC 的 `<State|MPos:...|WPos:...|Bf:...|FS:...|Pn:...|Ov:...|SD:...>` 报文。
 * 兼容传入完整对象（如 `{ state, raw, pins, planner_free, rx_buffer_free }`）或原始状态行字符串。
 */
export function parseGrblStatusReport(input, fallbackSummary = "") {
  let raw = "";
  if (typeof input === "string") {
    raw = input.trim();
  } else if (input && typeof input === "object") {
    raw = typeof input.raw === "string" ? input.raw.trim() : "";
  }

  // 从文本中提取 `<...>` 段
  const match = raw.match(/<([^>]+)>/);
  const inner = match ? match[1] : "";

  if (!inner && (!input || typeof input !== "object" || !input.state)) {
    return {
      online: false,
      state: "Offline",
      stateLabel: "未连接 / 无报文",
      tone: "off",
      mpos: null,
      wpos: null,
      wco: null,
      bf: null,
      fs: null,
      ov: null,
      pins: { raw: "", active: [] },
      sd: null,
      raw: raw || fallbackSummary || "",
    };
  }

  const fields = inner ? inner.split("|") : [];
  const rawState = (fields[0] || input?.state || "Unknown").trim();
  const baseState = rawState.split(":")[0];
  const meta = STATE_META[baseState] || { label: rawState || "未知状态", tone: "warn" };

  let mpos = null;
  let wpos = null;
  let wco = null;
  let bf = null;
  let fs = null;
  let ov = null;
  let pinsRaw = typeof input?.pins === "string" ? input.pins : "";
  let sd = null;

  for (let i = 1; i < fields.length; i++) {
    const f = fields[i].trim();
    if (f.startsWith("MPos:")) {
      mpos = parseTriplet(f.slice(5));
    } else if (f.startsWith("WPos:")) {
      wpos = parseTriplet(f.slice(5));
    } else if (f.startsWith("WCO:")) {
      wco = parseTriplet(f.slice(4));
    } else if (f.startsWith("Bf:")) {
      const parts = f.slice(3).split(",");
      const plannerFree = Number(parts[0]);
      const rxBufferFree = Number(parts[1]);
      if (Number.isFinite(plannerFree) || Number.isFinite(rxBufferFree)) {
        bf = {
          plannerFree: Number.isFinite(plannerFree) ? plannerFree : null,
          rxBufferFree: Number.isFinite(rxBufferFree) ? rxBufferFree : null,
        };
      }
    } else if (f.startsWith("FS:")) {
      const parts = f.slice(3).split(",");
      const feedRate = Number(parts[0]);
      const spindlePower = Number(parts[1]);
      fs = {
        feedRate: Number.isFinite(feedRate) ? feedRate : 0,
        spindlePower: Number.isFinite(spindlePower) ? spindlePower : 0,
      };
    } else if (f.startsWith("F:")) {
      const feedRate = Number(f.slice(2));
      if (Number.isFinite(feedRate)) {
        fs = { feedRate, spindlePower: fs?.spindlePower ?? 0 };
      }
    } else if (f.startsWith("Ov:")) {
      const parts = f.slice(3).split(",").map((v) => Number(v.trim()));
      if (parts.length >= 3 && parts.every(Number.isFinite)) {
        ov = { feed: parts[0], rapid: parts[1], spindle: parts[2] };
      }
    } else if (f.startsWith("Pn:")) {
      pinsRaw = f.slice(3).trim();
    } else if (f.startsWith("SD:")) {
      const sdBody = f.slice(3).trim();
      const comma = sdBody.indexOf(",");
      if (comma !== -1) {
        const pct = Number(sdBody.slice(0, comma));
        sd = {
          percent: Number.isFinite(pct) ? pct : null,
          path: sdBody.slice(comma + 1).trim(),
        };
      } else {
        sd = { percent: null, path: sdBody };
      }
    }
  }

  if (!bf && input && typeof input === "object") {
    if (Number.isFinite(input.planner_free) || Number.isFinite(input.rx_buffer_free)) {
      bf = {
        plannerFree: Number.isFinite(input.planner_free) ? input.planner_free : null,
        rxBufferFree: Number.isFinite(input.rx_buffer_free) ? input.rx_buffer_free : null,
      };
    }
  }

  if (!wpos && mpos && wco) {
    wpos = {
      x: mpos.x - wco.x,
      y: mpos.y - wco.y,
      z: mpos.z - wco.z,
    };
  }
  if (!mpos && wpos && wco) {
    mpos = {
      x: wpos.x + wco.x,
      y: wpos.y + wco.y,
      z: wpos.z + wco.z,
    };
  }

  const activePins = [];
  const seenPin = new Set();
  for (const ch of pinsRaw) {
    const code = ch.toUpperCase();
    if (seenPin.has(code)) continue;
    seenPin.add(code);
    const def = PIN_DEFINITIONS[code] || { label: `引脚 (${code})`, blocking: false };
    activePins.push({ code, label: def.label, blocking: def.blocking });
  }

  return {
    online: true,
    state: rawState,
    baseState,
    stateLabel: meta.label,
    tone: meta.tone,
    mpos,
    wpos,
    wco,
    bf,
    fs,
    ov,
    pins: {
      raw: pinsRaw,
      active: activePins,
      hasBlockingPin: activePins.some((p) => p.blocking),
    },
    sd,
    raw: raw || `<${rawState}>`,
  };
}

/**
 * 大鱼 DIY 翼宿 V1.0 (Yisu V1.0) 真实硬件与图纸包物理参数基线：
 * - 标称有效雕刻行程：100 × 100 mm（安全边距 5mm 时为 90 × 90 mm）
 * - 切割垫板：121.9 × 121.9 × 4.5 mm（底板外框 193 × 222 × 6 mm）
 * - 运动机构：3 根 140mm MGN9H 线性导轨 + 2 台 42 步进电机 (高 40mm) + Ø8×186mm 联动光轴 + GT2 同步带
 * - 激光总成：PETG 打印《激光头转接板_5W》+《X轴连接件》+《线束固定器》+ 24V 5W 半导体激光头
 * - 排烟与外罩：后置 4028 风扇 (24V 10000RPM) + G3 主板盖 + 3mm 半透亚克力顶部观察板 (186.8×213mm) 与前遮光板 (158×107mm)
 */
export const YISU_V1_PROFILE = {
  modelName: "大鱼 DIY 翼宿 V1.0",
  xTravelMm: 100,
  yTravelMm: 100,
  zTravelMm: 20,
  safeMarginMm: 5,
  cuttingMatSizeMm: 121.9,
  chassisWidthMm: 193,
  chassisDepthMm: 222,
  chassisHeightMm: 107,
  railSpec: "3 × 140mm MGN9H 线性滑轨",
  motorSpec: "2 × 42 步进电机 (40mm) + Ø8×186mm 联动轴",
  laserSpec: "24V 5W 激光头 + PETG 5W转接板总成",
  fanSpec: "4028 排烟风扇 (24V 10000RPM)",
};

/**
 * 计算三维机台工作区尺寸、板材外框尺寸、板材台面起点坐标 (`offsetX`, `offsetY`) 与雕刻内容在材料内的相对位置 (`textOffsetX`, `textOffsetY`)。
 * - 默认情况（`materialConfig.autoSize !== false`）下，板材宽高与 G-code 刀路包络严格 1:1 同步；
 * - 支持用户手动调整材料外框尺寸（`widthMm`、`heightMm`、`thicknessMm`，自动限制不小于雕刻刀路尺寸且不超出机台行程）；
 * - 支持调整激光雕刻文字/刀路在材料内的位置（`textOffsetX`、`textOffsetY`），严格钳制在材料四周边距内（`0 <= minX + textOffsetX` 且 `maxX + textOffsetX <= materialWidthMm`），确保怎么调整都在材料内部、绝不超出材料外框。
 */
export function resolveMachineWorkspace(
  machineLimits,
  toolpathBounds,
  workflowArtifacts,
  materialConfig = null,
) {
  const xTravelMm = Number(machineLimits?.x_travel_mm) > 0
    ? Number(machineLimits.x_travel_mm)
    : YISU_V1_PROFILE.xTravelMm;
  const yTravelMm = Number(machineLimits?.y_travel_mm) > 0
    ? Number(machineLimits.y_travel_mm)
    : YISU_V1_PROFILE.yTravelMm;
  const zTravelMm = Number(machineLimits?.z_travel_mm) > 0
    ? Number(machineLimits.z_travel_mm)
    : YISU_V1_PROFILE.zTravelMm;

  // G-code 刀路包络真实尺寸
  const minBoundX = Number.isFinite(Number(toolpathBounds?.minX)) ? Number(toolpathBounds.minX) : 0;
  const minBoundY = Number.isFinite(Number(toolpathBounds?.minY)) ? Number(toolpathBounds.minY) : 0;
  const maxBoundX = Number.isFinite(Number(toolpathBounds?.maxX)) ? Number(toolpathBounds.maxX) : 0;
  const maxBoundY = Number.isFinite(Number(toolpathBounds?.maxY)) ? Number(toolpathBounds.maxY) : 0;

  const gcodeWidth = Number(toolpathBounds?.widthMm) > 0
    ? Number(toolpathBounds.widthMm)
    : Math.max(0, maxBoundX - Math.min(0, minBoundX));
  const gcodeHeight = Number(toolpathBounds?.heightMm) > 0
    ? Number(toolpathBounds.heightMm)
    : Math.max(0, maxBoundY - Math.min(0, minBoundY));

  const rawAutoW = gcodeWidth > 0
    ? gcodeWidth
    : Number(workflowArtifacts?.width_mm) > 0
    ? Number(workflowArtifacts.width_mm)
    : Math.min(60, xTravelMm);
  const rawAutoH = gcodeHeight > 0
    ? gcodeHeight
    : Number(workflowArtifacts?.height_mm) > 0
    ? Number(workflowArtifacts.height_mm)
    : Math.min(60, yTravelMm);

  const autoWidthMm = clamp(Number(rawAutoW.toFixed(1)), 1, xTravelMm);
  const autoHeightMm = clamp(Number(rawAutoH.toFixed(1)), 1, yTravelMm);

  // 允许用户在 [1, xTravelMm] / [1, yTravelMm] 范围内自由调节 3D 材料外框宽高 W/H；
  // 当材料宽高小于原始刀路包络时自动计算缩放比 toolpathScaleX/Y，确保刀路与激光头始终跟随材料且不越界
  const minMatWidthMm = 1;
  const minMatHeightMm = 1;

  const isCustomSize = materialConfig?.autoSize === false;
  const parsedCustomW = Number(materialConfig?.widthMm);
  const parsedCustomH = Number(materialConfig?.heightMm);
  const materialWidthMm = isCustomSize && Number.isFinite(parsedCustomW) && parsedCustomW > 0
    ? clamp(Number(parsedCustomW.toFixed(1)), minMatWidthMm, xTravelMm)
    : autoWidthMm;
  const materialHeightMm = isCustomSize && Number.isFinite(parsedCustomH) && parsedCustomH > 0
    ? clamp(Number(parsedCustomH.toFixed(1)), minMatHeightMm, yTravelMm)
    : autoHeightMm;
  const thicknessMm = clamp(
    Number(materialConfig?.thicknessMm ?? workflowArtifacts?.thickness_mm) || 3,
    0.5,
    20,
  );

  // 材料在机台台面上的起点坐标 (X0, Y0)，钳制在机台有效行程内
  const maxMaterialOffsetX = Math.max(0, Number((xTravelMm - materialWidthMm).toFixed(1)));
  const maxMaterialOffsetY = Math.max(0, Number((yTravelMm - materialHeightMm).toFixed(1)));
  const offsetX = clamp(
    Number(Number(materialConfig?.offsetX || 0).toFixed(1)),
    0,
    maxMaterialOffsetX,
  );
  const offsetY = clamp(
    Number(Number(materialConfig?.offsetY || 0).toFixed(1)),
    0,
    maxMaterialOffsetY,
  );

  // 激光雕刻文字/刀路在材料内部的相对位置 (textOffsetX, textOffsetY)
  // 严格限制在 [minTextOffset, maxTextOffset] 闭区间内，保证雕刻轨迹任何一点都不超出材料四边
  const contentMaxX = Math.max(gcodeWidth, maxBoundX);
  const contentMaxY = Math.max(gcodeHeight, maxBoundY);
  const toolpathScaleX = contentMaxX > 0 && materialWidthMm < contentMaxX
    ? Number((materialWidthMm / contentMaxX).toFixed(4))
    : 1;
  const toolpathScaleY = contentMaxY > 0 && materialHeightMm < contentMaxY
    ? Number((materialHeightMm / contentMaxY).toFixed(4))
    : 1;
  const effectiveContentMaxX = Number((contentMaxX * toolpathScaleX).toFixed(2));
  const effectiveContentMaxY = Number((contentMaxY * toolpathScaleY).toFixed(2));

  const minTextOffsetX = minBoundX < 0
    ? clamp(Number((-minBoundX * toolpathScaleX).toFixed(1)), 0, materialWidthMm)
    : 0;
  const minTextOffsetY = minBoundY < 0
    ? clamp(Number((-minBoundY * toolpathScaleY).toFixed(1)), 0, materialHeightMm)
    : 0;
  const maxTextOffsetX = Math.max(
    minTextOffsetX,
    Number(Math.max(0, materialWidthMm - effectiveContentMaxX).toFixed(1)),
  );
  const maxTextOffsetY = Math.max(
    minTextOffsetY,
    Number(Math.max(0, materialHeightMm - effectiveContentMaxY).toFixed(1)),
  );

  const rawTextOffsetX = Number(
    materialConfig?.textOffsetX ?? materialConfig?.contentOffsetX ?? 0,
  );
  const rawTextOffsetY = Number(
    materialConfig?.textOffsetY ?? materialConfig?.contentOffsetY ?? 0,
  );
  const textOffsetX = clamp(
    Number((Number.isFinite(rawTextOffsetX) ? rawTextOffsetX : 0).toFixed(1)),
    minTextOffsetX,
    maxTextOffsetX,
  );
  const textOffsetY = clamp(
    Number((Number.isFinite(rawTextOffsetY) ? rawTextOffsetY : 0).toFixed(1)),
    minTextOffsetY,
    maxTextOffsetY,
  );

  // 雕刻刀路与激光头在机台世界坐标系下的合成起点 (材料起点 + 材料内偏移)
  const toolpathOffsetX = Number((offsetX + textOffsetX).toFixed(1));
  const toolpathOffsetY = Number((offsetY + textOffsetY).toFixed(1));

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
    toolpathScaleX,
    toolpathScaleY,
    hasHardwareLimits: Boolean(
      machineLimits?.from_hardware ||
      (Number(machineLimits?.x_travel_mm) > 0 && Number(machineLimits?.y_travel_mm) > 0 && machineLimits?.from_hardware !== false)
    ),
    material: {
      name: materialConfig?.name || workflowArtifacts?.material || "椴木板",
      widthMm: materialWidthMm,
      heightMm: materialHeightMm,
      thicknessMm,
      minWidthMm: minMatWidthMm,
      minHeightMm: minMatHeightMm,
      autoWidthMm,
      autoHeightMm,
      autoSize: !isCustomSize,
      offsetX,
      offsetY,
      maxOffsetX: maxMaterialOffsetX,
      maxOffsetY: maxMaterialOffsetY,
      textOffsetX,
      textOffsetY,
      minTextOffsetX,
      maxTextOffsetX,
      minTextOffsetY,
      maxTextOffsetY,
      toolpathOffsetX,
      toolpathOffsetY,
      toolpathScaleX,
      toolpathScaleY,
    },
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

export const MAX_XY_TRAVEL_MM = 2000;
export const MAX_Z_TRAVEL_MM = 500;

export function normalizeWorkspaceLimits(patch = {}, base = null) {
  const fallback = base || {
    x_travel_mm: YISU_V1_PROFILE.xTravelMm,
    y_travel_mm: YISU_V1_PROFILE.yTravelMm,
    z_travel_mm: YISU_V1_PROFILE.zTravelMm,
    from_hardware: false,
  };
  return {
    ...fallback,
    ...patch,
    x_travel_mm: clamp(
      Number(patch?.x_travel_mm ?? fallback.x_travel_mm) || YISU_V1_PROFILE.xTravelMm,
      20,
      MAX_XY_TRAVEL_MM,
    ),
    y_travel_mm: clamp(
      Number(patch?.y_travel_mm ?? fallback.y_travel_mm) || YISU_V1_PROFILE.yTravelMm,
      20,
      MAX_XY_TRAVEL_MM,
    ),
    z_travel_mm: clamp(
      Number(patch?.z_travel_mm ?? fallback.z_travel_mm) || YISU_V1_PROFILE.zTravelMm,
      5,
      MAX_Z_TRAVEL_MM,
    ),
  };
}

export function buildTwinConnectionPayload({
  mode = "network",
  port = "",
  baudrate = 115200,
  networkHost = "",
  telnetPort = 23,
} = {}) {
  if (mode === "serial") {
    return {
      connection_mode: "serial",
      port,
      baudrate: Number(baudrate) || 115200,
    };
  }
  const parsedTelnetPort = Number(telnetPort) || 23;
  return {
    connection_mode: "network",
    network_host: networkHost,
    host: networkHost,
    network_telnet_port: parsedTelnetPort,
    telnet_port: parsedTelnetPort,
  };
}

/**
 * 数字孪生页急停目标（2026-11-05）：与工作台 / 画板共用 `stopPageTarget` 两段式机制——
 * 任务运行中先按任务编号走原设备通道，失败（后端已找不到任务或通道挂起超时）再按页面连接目标写 0x18；
 * 无运行任务时绝不带旧任务编号，直接按页面连接目标急停。目标未填写时为 null（绝不猜设备）。
 */
export function twinEstopContext({
  isJobRunning,
  selectedWorkflowId,
  connectionPayload,
  recordedTarget,
} = {}) {
  const jobId = isJobRunning && typeof selectedWorkflowId === "string" ? selectedWorkflowId.trim() : "";
  return visibleEstopContext(jobId, estopTargetArgs(connectionPayload), recordedTarget);
}

/**
 * 判断数字孪生页当前是否允许切换回内置演示刀路：
 * 有任务正在发送或运行中时禁止切回演示刀路，以免清空 `selectedWorkflowId` / `jobSendResult` 导致急停丢失原任务通道。
 */
export function canResetTwinToDemo({ jobStatus = "", jobSendResult = null } = {}) {
  return !(jobStatus === "sending" || jobStatus === "running" || Boolean(jobSendResult?.running));
}

/**
 * 判断机台是否具备有效 Z 轴（2026-11-26 r65）：
 * - FluidNC 返回 `features.axes` 时，直接以其中是否包含 `"z"` 为准；
 * - 未返回 `features.axes`（经典 GRBL 或未握手）时，退回原有行程与实时坐标启发式判断。
 */
export function resolveTwinHasZAxis({
  workspace = null,
  machineLimits = null,
  machineFeatures = null,
  telemetry = null,
} = {}) {
  if (Array.isArray(machineFeatures?.axes)) {
    return machineFeatures.axes.some((axis) => String(axis || "").trim().toLowerCase() === "z");
  }
  return (
    (Boolean(workspace?.hasHardwareLimits)
      && Number(machineLimits?.z_travel_mm) > 0
      && Number(machineLimits?.z_travel_mm) !== YISU_V1_PROFILE.zTravelMm)
    || Math.abs(Number(telemetry?.wpos?.z) || 0) > 1e-4
    || Math.abs(Number(telemetry?.mpos?.z) || 0) > 1e-4
  );
}

/**
 * 判断 FluidNC `speed_map` 是否为线性的 `0=0% ... <max>=100%`：
 * 要求至少 2 个点、首点 `0=0%`、末点 `<max>=100%`（`max > 0`）、转速严格递增，且各点百分比与线性比例误差不超过 0.05%。
 */
export function isLinearSpeedMap(rawSpeedMap) {
  if (typeof rawSpeedMap !== "string") return true;
  const cleaned = rawSpeedMap.trim().replace(/^["']|["']$/g, "").trim();
  if (!cleaned) return true;
  const tokens = cleaned.split(/\s+/).filter(Boolean);
  if (tokens.length < 2) return false;
  const points = [];
  for (const token of tokens) {
    const match = /^([+-]?\d+(?:\.\d+)?)=([+-]?\d+(?:\.\d+)?)%$/.exec(token);
    if (!match) return false;
    const speed = Number(match[1]);
    const pct = Number(match[2]);
    if (!Number.isFinite(speed) || !Number.isFinite(pct)) return false;
    points.push({ speed, pct });
  }
  if (Math.abs(points[0].speed) > 1e-6 || Math.abs(points[0].pct) > 0.05) return false;
  const last = points[points.length - 1];
  if (!(last.speed > 0) || Math.abs(last.pct - 100) > 0.05) return false;
  for (let i = 1; i < points.length; i += 1) {
    if (!(points[i].speed > points[i - 1].speed)) return false;
    const expectedPct = (points[i].speed / last.speed) * 100;
    if (Math.abs(points[i].pct - expectedPct) > 0.05) return false;
  }
  return true;
}

export const NONLINEAR_SPEED_MAP_WARNING =
  "固件 speed_map 非线性，MOSS 按 $30 线性换算的功率百分比与实际出光可能不一致";

/** 提取 FluidNC 固件上报的气泵接线状态与 `speed_map` 展示摘要（仅展示，不改功率换算）。 */
export function describeMachinePeripherals(machineFeatures) {
  if (!machineFeatures || typeof machineFeatures !== "object") return null;
  const airCap = machineFeatures.air_assist && typeof machineFeatures.air_assist === "object"
    ? machineFeatures.air_assist
    : null;
  const hasAirField = typeof machineFeatures.has_air_assist === "boolean" || Boolean(airCap);
  const speedMap = typeof machineFeatures.speed_map === "string" && machineFeatures.speed_map.trim()
    ? machineFeatures.speed_map.trim()
    : "";
  if (!hasAirField && !speedMap) return null;
  let airAssistLabel = null;
  if (airCap?.state === "present") {
    const cmd = typeof airCap.command === "string" ? airCap.command.trim().toUpperCase() : "";
    airAssistLabel = cmd === "M7" || cmd === "M8" ? `已接线 (${cmd})` : "已接线";
  } else if (airCap?.state === "absent") {
    airAssistLabel = "未接线";
  } else if (airCap?.state === "unknown") {
    airAssistLabel = "未知";
  } else if (typeof machineFeatures.has_air_assist === "boolean") {
    airAssistLabel = machineFeatures.has_air_assist ? "已接线" : "未接线";
  }
  return {
    airAssistLabel,
    speedMap: speedMap || null,
    speedMapWarning: speedMap && !isLinearSpeedMap(speedMap) ? NONLINEAR_SPEED_MAP_WARNING : "",
  };
}

/**
 * 根据后端 `/api/connection/check` 确实提供的 `features.{has_door, has_estop_or_fault_pin}` 与实时 `<...|Pn:...>` 报告，
 * 计算数字孪生“限位与安全开关”状态：
 * - 未连接、经典 GRBL 或旧后端未返回完整 `features` 时，`state` 记为 `"unknown"`；
 * - 后端未解析限位开关引脚，绝不给出“无限位或控制开关”这类否定判断。
 */
export function resolveTwinSafetySwitchStatus({ telemetry = null, machineFeatures = null } = {}) {
  const hasDoorField = typeof machineFeatures?.has_door === "boolean";
  const hasEstopField = typeof machineFeatures?.has_estop_or_fault_pin === "boolean";
  const configured = [];
  if (machineFeatures?.has_door === true) configured.push("安全门");
  if (machineFeatures?.has_estop_or_fault_pin === true) configured.push("急停/故障输入");

  const featuresKnown = hasDoorField && hasEstopField;
  if (!telemetry?.online) {
    return {
      state: featuresKnown || configured.length > 0 ? "idle" : "unknown",
      text: "尚未读取控制器状态",
    };
  }
  if (configured.length > 0) {
    return {
      state: "ok",
      text: `${configured.join("、")}正常 · 当前无触发信号`,
    };
  }
  if (!featuresKnown) {
    return {
      state: "unknown",
      text: "开关配置未知 · 当前无触发信号",
    };
  }
  return {
    state: "unknown",
    text: "未配置安全门或急停输入 · 当前无触发信号",
  };
}

/** 数字孪生材料配置本地存储键（N6：材料内偏移控件已删除，读写时恒置 0 并清除遗留偏移键）。 */
export const TWIN_MATERIAL_STORAGE_KEY = "moss_yisu_material_config_v1";
const LEGACY_TWIN_OFFSET_KEYS = ["textOffsetX", "textOffsetY", "contentOffsetX", "contentOffsetY"];

function sanitizeTwinMaterialBase(raw) {
  const src = raw && typeof raw === "object" ? raw : {};
  return {
    autoSize: Boolean(src.autoSize),
    widthMm: Number(src.widthMm) > 0 ? Number(src.widthMm) : 80,
    heightMm: Number(src.heightMm) > 0 ? Number(src.heightMm) : 80,
    thicknessMm: Number(src.thicknessMm) > 0 ? Number(src.thicknessMm) : 3,
    offsetX: Number.isFinite(Number(src.offsetX)) ? Number(src.offsetX) : 0,
    offsetY: Number.isFinite(Number(src.offsetY)) ? Number(src.offsetY) : 0,
  };
}

/**
 * 读取数字孪生材料配置：恒令 `textOffsetX = 0`、`textOffsetY = 0`，
 * 若本地存储中残留旧偏移字段则当场清理写回，确保 3D 预览与真实刀路一致。
 */
export function loadTwinMaterialConfig(storage = globalThis.localStorage) {
  try {
    const raw = storage?.getItem?.(TWIN_MATERIAL_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === "object") {
        const cleaned = sanitizeTwinMaterialBase(parsed);
        const hadLegacyOffset = LEGACY_TWIN_OFFSET_KEYS.some((key) => key in parsed);
        if (hadLegacyOffset) {
          try {
            storage?.setItem?.(TWIN_MATERIAL_STORAGE_KEY, JSON.stringify(cleaned));
          } catch (_writeErr) {
            // 存储不可写时仍保证内存态偏移归零
          }
        }
        return { ...cleaned, textOffsetX: 0, textOffsetY: 0 };
      }
    }
  } catch (_e) {
    // ignore
  }
  return {
    autoSize: false,
    widthMm: 80,
    heightMm: 80,
    thicknessMm: 3,
    offsetX: 0,
    offsetY: 0,
    textOffsetX: 0,
    textOffsetY: 0,
  };
}

/** 合并并持久化数字孪生材料配置：丢弃任何材料内偏移字段，内存态恒保持 `textOffsetX = 0, textOffsetY = 0`。 */
export function saveTwinMaterialConfig(prev, patch, storage = globalThis.localStorage) {
  const merged = { ...(prev && typeof prev === "object" ? prev : {}), ...(patch && typeof patch === "object" ? patch : {}) };
  const cleaned = sanitizeTwinMaterialBase(merged);
  try {
    storage?.setItem?.(TWIN_MATERIAL_STORAGE_KEY, JSON.stringify(cleaned));
  } catch (_e) {
    // ignore
  }
  return { ...cleaned, textOffsetX: 0, textOffsetY: 0 };
}

/**
 * 判定数字孪生当前所选通道是否与实际已连接设备一致（C1-1，safety.md）：
 * - 未连接或所选通道与已连接目标不一致时，`channelConnected` 为 `false`：
 *   不将另一通道的 `features` / `liveStatus.raw` 喂入实时坐标与外设，
 *   并禁止向未握手通道发 `/api/safe-action {action:"status"}`（防止反复打开未连接串口触发 DTR 复位）。
 */
export function resolveTwinChannelSyncState(connectionStatus, form) {
  const connected = connectionStatus?.connected === true;
  if (!connected) {
    return {
      channelConnected: false,
      mismatchTargetKey: "",
      canSampleTelemetry: false,
      showPeripherals: false,
      liveFeatures: null,
      liveStatusRaw: "",
      reason: "所选通道未连接",
    };
  }
  const mismatchKey = connectedTargetMismatch(connectionStatus, form);
  if (mismatchKey) {
    const elsewhere = describeConnectedTargetKey(mismatchKey);
    return {
      channelConnected: false,
      mismatchTargetKey: mismatchKey,
      canSampleTelemetry: false,
      showPeripherals: false,
      liveFeatures: null,
      liveStatusRaw: "",
      reason: `所选通道未连接（当前连着的是${elsewhere.modeLabel} ${elsewhere.targetText}）`,
    };
  }
  return {
    channelConnected: true,
    mismatchTargetKey: "",
    canSampleTelemetry: true,
    showPeripherals: true,
    liveFeatures: connectionStatus?.features || null,
    liveStatusRaw: typeof connectionStatus?.liveStatus?.raw === "string" ? connectionStatus.liveStatus.raw : "",
    reason: "",
  };
}

/** 校验数字孪生手填 X/Y 行程输入（空串表示清除手填恢复固件/默认，否则须在 minMm～maxMm 范围内）。 */
export function validateManualTravelInput(raw, { minMm = 20, maxMm = 2000 } = {}) {
  const trimmed = String(raw ?? "").trim();
  if (trimmed === "") {
    return { ok: true, value: null, error: "" };
  }
  const num = Number(trimmed);
  if (!Number.isFinite(num)) {
    return { ok: false, value: null, error: `请输入有效数字（${minMm}～${maxMm} mm）` };
  }
  if (num < minMm) {
    return { ok: false, value: null, error: `行程不能小于 ${minMm} mm（留空可恢复默认或固件行程）` };
  }
  if (num > maxMm) {
    return { ok: false, value: null, error: `行程不能超过 ${maxMm} mm` };
  }
  return { ok: true, value: num, error: "" };
}

/** 合并同设备目标的 X/Y 手填行程防抖补丁，防止快速连续输入 X 与 Y 时后者覆盖前者。 */
export function mergePendingTravelPatch(pending, target, field, value) {
  if (pending && connectionTargetKey(pending.target) === connectionTargetKey(target)) {
    return {
      patch: { ...pending.patch, [field]: value },
      target,
    };
  }
  return {
    patch: { [field]: value },
    target,
  };
}

/** 从待提交防抖补丁中移除单轴字段（单轴输入非法时只取消该轴，保留另一轴已合并的有效改动）。 */
export function removePendingTravelField(pending, field) {
  if (!pending?.patch || !(field in pending.patch)) return pending;
  const nextPatch = { ...pending.patch };
  delete nextPatch[field];
  if (Object.keys(nextPatch).length === 0) return null;
  return { ...pending, patch: nextPatch };
}
