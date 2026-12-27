// G-code 纯文本刀路解析（模态跟踪 G0/G1/G2/G3/G20/G21/G90/G91/G92/M3/M4/M5/M7/M8/M9/F/S）：
// 位于 shared 层的 twin/ 下，供 gcodeWorkerClient.js 与 features/twin/twinState.js 共用。
import { formatLayerSummaryRows } from "../shared/engrave/jobSummaryView.js";
import {
  TWIN_ARC_POINT_BUDGET,
  parseGcodeCompact,
  tessellateTwinArc,
} from "./twinBundle.js";

export const DEFAULT_TRAVEL_RATE_MM_MIN = 3000;
export const DEFAULT_FEED_RATE_MM_MIN = 1200;
export const DEFAULT_POWER_SCALE = 1000;

const COMPACT_TEXT_THRESHOLD_CHARS = 256 * 1024;
const LAYER_COMMENT_RE = /^;\s*LAYER\s+(\d+)\/(\d+)\s+(image|engrave|cut)\b(.*)$/i;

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
