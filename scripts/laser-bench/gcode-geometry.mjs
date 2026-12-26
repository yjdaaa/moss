// 独立 G-code 几何解析器（不复用 MOSS 后端或模拟器解析逻辑）：
// - 完整解析 G0/G1/G2/G3、G4、G17、G20/G21、G90/G91、G90.1/G91.1、G92、G93/G94、M3/M4/M5/M7/M8/M9/M2/M30、S/F/P 与模态；
// - 仅统计真正出光的运动段（G1/G2/G3 且 M3/M4 且 S > 0 且位移 > 0）；G0 无论 S 值如何均不出光（GRBL $32=1）；
// - 同时追踪物理机头相对坐标（headPos，原点在任务起始激光头位置）与工件坐标（workPos，受 G92 影响）；
// - 遇到不认识的 G/M/轴指令、语法错误、圆弧参数非法或缺少坐标时严格抛错，绝不静默跳过。

const DEFAULT_ARC_CHORD_ERROR_MM = 0.005;

const ALLOWED_G_CODES = new Set([
  "0", "1", "2", "3", "4",
  "17", "20", "21",
  "90", "91", "90.1", "91.1",
  "92", "93", "94",
]);

const ALLOWED_M_CODES = new Set([0, 1, 2, 3, 4, 5, 7, 8, 9, 30]);
const ALLOWED_WORD_LETTERS = new Set(["G", "M", "X", "Y", "Z", "I", "J", "K", "R", "F", "S", "P"]);
const MOTION_G_CODES = new Set(["0", "1", "2", "3"]);

export class GcodeParseError extends Error {
  constructor(message, { lineNo = null, rawLine = "" } = {}) {
    super(lineNo ? `G-code 第 ${lineNo} 行解析失败：${message}` : `G-code 解析失败：${message}`);
    this.name = "GcodeParseError";
    this.lineNo = lineNo;
    this.rawLine = rawLine;
  }
}

function normalizeGCode(value) {
  const rounded = Math.round(value * 10) / 10;
  if (Math.abs(value - rounded) > 1e-6) return String(value);
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(1);
}

/** 剥离 `;` 行尾注释与 `(...)` 括号注释，未闭合括号抛错。 */
export function stripCommentsStrict(rawLine, lineNo = null) {
  const str = String(rawLine ?? "");
  let out = "";
  let depth = 0;
  for (let i = 0; i < str.length; i += 1) {
    const ch = str[i];
    if (ch === ";" && depth === 0) break;
    if (ch === "(") {
      depth += 1;
      continue;
    }
    if (ch === ")") {
      if (depth === 0) {
        throw new GcodeParseError("多余的右括号注释符 ')'", { lineNo, rawLine: str });
      }
      depth -= 1;
      continue;
    }
    if (depth === 0) out += ch;
  }
  if (depth !== 0) {
    throw new GcodeParseError("括号注释未闭合", { lineNo, rawLine: str });
  }
  return out.trim();
}

/** 将剥除注释后的单行 G-code 严格分词为词项列表，遇任意未知字符或残缺词项抛错。 */
export function tokenizeGcodeLineStrict(cleanLine, lineNo = null, rawLine = cleanLine) {
  const trimmed = cleanLine.trim();
  if (!trimmed || trimmed === "%") return { lineNumber: null, words: [] };
  if (trimmed.startsWith("$")) {
    throw new GcodeParseError(`不允许控制器系统命令：${trimmed}`, { lineNo, rawLine });
  }

  const words = [];
  let lineNumber = null;
  let pos = 0;
  const len = trimmed.length;
  const wordRe = /^([A-Za-z])\s*([+-]?(?:\d+(?:\.\d*)?|\.\d+))/;

  while (pos < len) {
    while (pos < len && /\s/.test(trimmed[pos])) pos += 1;
    if (pos >= len) break;
    const slice = trimmed.slice(pos);
    const m = wordRe.exec(slice);
    if (!m) {
      throw new GcodeParseError(`无法识别的词项 "${slice.slice(0, 24)}"`, { lineNo, rawLine });
    }
    const letter = m[1].toUpperCase();
    const value = Number(m[2]);
    if (!Number.isFinite(value)) {
      throw new GcodeParseError(`词项 ${letter}${m[2]} 含非法数值`, { lineNo, rawLine });
    }
    pos += m[0].length;
    if (letter === "N" && words.length === 0 && lineNumber === null) {
      if (!Number.isInteger(value) || value < 0) {
        throw new GcodeParseError(`非法行号 N${m[2]}`, { lineNo, rawLine });
      }
      lineNumber = value;
      continue;
    }
    if (!ALLOWED_WORD_LETTERS.has(letter)) {
      throw new GcodeParseError(`不支持的 G-code 字母指令 ${letter}${m[2]}`, { lineNo, rawLine });
    }
    words.push({ letter, value });
  }
  return { lineNumber, words };
}

/** 将 G2（顺时针）/ G3（逆时针）圆弧离散为弦高误差不超过 maxChordErrorMm 的直线段。 */
function discretizeArc({
  x1, y1, x2, y2,
  clockwise,
  hasI, hasJ, iVal, jVal,
  hasR, rVal,
  arcAbsCenter,
  maxChordErrorMm,
  lineNo,
  rawLine,
}) {
  if (hasR && (hasI || hasJ)) {
    throw new GcodeParseError("圆弧指令不能同时指定 I/J 与 R", { lineNo, rawLine });
  }
  if (!hasR && !hasI && !hasJ) {
    throw new GcodeParseError("圆弧指令缺少圆心偏移 I/J 或半径 R", { lineNo, rawLine });
  }

  let cx;
  let cy;
  let radius;
  const dist = Math.hypot(x2 - x1, y2 - y1);

  if (hasR) {
    if (dist < 1e-6) {
      throw new GcodeParseError("R 格式圆弧起点与终点重合，无法确定整圆圆心", { lineNo, rawLine });
    }
    radius = Math.abs(rVal);
    const half = dist / 2;
    if (radius < half - 1e-4) {
      throw new GcodeParseError(`圆弧半径 R=${rVal} 小于弦长一半 ${half.toFixed(4)} mm`, { lineNo, rawLine });
    }
    const h = Math.sqrt(Math.max(0, radius * radius - half * half));
    const mx = (x1 + x2) / 2;
    const my = (y1 + y2) / 2;
    // 从起点指向终点的左法向量 (-dy/dist, dx/dist)
    const nx = -(y2 - y1) / dist;
    const ny = (x2 - x1) / dist;
    // 正 R 取劣弧（<=180°），负 R 取优弧（>180°）：
    // CCW(G3) 劣弧圆心在左侧(+n)，优弧在右侧(-n)；CW(G2) 相反。
    const chooseLeft = clockwise ? (rVal < 0) : (rVal > 0);
    const sign = chooseLeft ? 1 : -1;
    cx = mx + sign * h * nx;
    cy = my + sign * h * ny;
  } else {
    cx = arcAbsCenter ? (hasI ? iVal : x1) : x1 + (hasI ? iVal : 0);
    cy = arcAbsCenter ? (hasJ ? jVal : y1) : y1 + (hasJ ? jVal : 0);
    const r1 = Math.hypot(x1 - cx, y1 - cy);
    const r2 = Math.hypot(x2 - cx, y2 - cy);
    if (r1 < 1e-6) {
      throw new GcodeParseError("圆弧起点与圆心重合（半径为 0）", { lineNo, rawLine });
    }
    if (Math.abs(r1 - r2) > Math.max(0.05, r1 * 0.02)) {
      throw new GcodeParseError(`圆弧起止半径不一致（r1=${r1.toFixed(4)}, r2=${r2.toFixed(4)}）`, { lineNo, rawLine });
    }
    radius = (r1 + r2) / 2;
  }

  const startAngle = Math.atan2(y1 - cy, x1 - cx);
  let sweep;
  if (dist < 1e-6) {
    // I/J 格式起止点重合代表整圆
    sweep = clockwise ? -2 * Math.PI : 2 * Math.PI;
  } else {
    const endAngle = Math.atan2(y2 - cy, x2 - cx);
    sweep = endAngle - startAngle;
    if (clockwise) {
      if (sweep >= 0) sweep -= 2 * Math.PI;
    } else if (sweep <= 0) {
      sweep += 2 * Math.PI;
    }
  }

  const absSweep = Math.abs(sweep);
  const cosHalf = Math.max(-1, Math.min(1, 1 - Math.min(maxChordErrorMm, radius * 0.5) / radius));
  const maxStep = Math.max(1e-4, 2 * Math.acos(cosHalf));
  const steps = Math.max(4, Math.ceil(absSweep / Math.min(maxStep, Math.PI / 8)));

  const pts = [[x1, y1]];
  for (let s = 1; s < steps; s += 1) {
    const a = startAngle + (sweep * s) / steps;
    pts.push([cx + radius * Math.cos(a), cy + radius * Math.sin(a)]);
  }
  pts.push([x2, y2]);
  return pts;
}

/**
 * 解析完整 G-code 文本，输出物理机头坐标系（+X 向右、+Y 向上，单位 mm，原点在任务起始激光头处）的出光运动段与统计。
 */
export function parseGcodeGeometry(gcodeText, options = {}) {
  if (typeof gcodeText !== "string") {
    throw new GcodeParseError("G-code 内容必须是字符串");
  }
  const maxChordErrorMm = Number(options.arcChordErrorMm) > 0 ? Number(options.arcChordErrorMm) : DEFAULT_ARC_CHORD_ERROR_MM;
  const rawLines = gcodeText.split(/\r?\n/);

  let unitScale = 1.0; // G21=mm, G20=inch(25.4)
  let distanceMode = "G90";
  let arcAbsCenter = false; // G91.1 default
  let motionMode = "G0";
  let spindleMode = "M5"; // M3 | M4 | M5
  let modalS = 0;
  let feedRate = 0;

  let workX = 0;
  let workY = 0;
  let workZ = 0;
  let g92OffX = 0;
  let g92OffY = 0;
  let g92OffZ = 0;
  let initialG92 = null;

  const segments = [];
  let nonEmptyLines = 0;
  let rapidCount = 0;
  let coastCount = 0;
  let totalBurnLengthMm = 0;
  let totalTravelLengthMm = 0;
  let minS = Infinity;
  let maxS = 0;
  let hasArcs = false;
  let programEnded = false;

  for (let idx = 0; idx < rawLines.length; idx += 1) {
    const lineNo = idx + 1;
    const rawLine = rawLines[idx];
    const clean = stripCommentsStrict(rawLine, lineNo);
    if (!clean) continue;
    nonEmptyLines += 1;

    const { words } = tokenizeGcodeLineStrict(clean, lineNo, rawLine);
    if (words.length === 0) continue;

    let lineMotion = null;
    let isDwell = false;
    let isG92 = false;
    const coords = {};
    let hasI = false;
    let hasJ = false;
    let hasK = false;
    let hasR = false;
    let iVal = 0;
    let jVal = 0;
    let rVal = 0;
    let seenS = null;
    let lineEndProgram = false;

    for (const { letter, value } of words) {
      if (letter === "G") {
        const code = normalizeGCode(value);
        if (!ALLOWED_G_CODES.has(code)) {
          throw new GcodeParseError(`遇到不认识或不支持的运动/G 指令 G${code}`, { lineNo, rawLine });
        }
        if (MOTION_G_CODES.has(code)) {
          if (lineMotion !== null && lineMotion !== `G${code}`) {
            throw new GcodeParseError(`同一行包含多个运动指令 ${lineMotion} 与 G${code}`, { lineNo, rawLine });
          }
          lineMotion = `G${code}`;
        } else if (code === "4") {
          isDwell = true;
        } else if (code === "20") {
          unitScale = 25.4;
        } else if (code === "21") {
          unitScale = 1.0;
        } else if (code === "90") {
          distanceMode = "G90";
        } else if (code === "91") {
          distanceMode = "G91";
        } else if (code === "90.1") {
          arcAbsCenter = true;
        } else if (code === "91.1") {
          arcAbsCenter = false;
        } else if (code === "92") {
          isG92 = true;
        }
      } else if (letter === "M") {
        const code = Math.round(value);
        if (Math.abs(value - code) > 1e-6 || !ALLOWED_M_CODES.has(code)) {
          throw new GcodeParseError(`不支持的 M 指令 M${value}`, { lineNo, rawLine });
        }
        if (code === 3) spindleMode = "M3";
        else if (code === 4) spindleMode = "M4";
        else if (code === 5) spindleMode = "M5";
        else if (code === 2 || code === 30) {
          spindleMode = "M5";
          lineEndProgram = true;
        }
      } else if (letter === "S") {
        if (value < 0) {
          throw new GcodeParseError(`S 功率值不能为负数（S${value}）`, { lineNo, rawLine });
        }
        seenS = value;
      } else if (letter === "F") {
        if (value <= 0) {
          throw new GcodeParseError(`进给速度 F 必须大于 0（F${value}）`, { lineNo, rawLine });
        }
        feedRate = value * unitScale;
      } else if (letter === "X" || letter === "Y" || letter === "Z") {
        if (Object.hasOwn(coords, letter)) {
          throw new GcodeParseError(`同一行重复出现坐标字 ${letter}`, { lineNo, rawLine });
        }
        coords[letter] = value * unitScale;
      } else if (letter === "I") {
        hasI = true;
        iVal = value * unitScale;
      } else if (letter === "J") {
        hasJ = true;
        jVal = value * unitScale;
      } else if (letter === "K") {
        hasK = true;
      } else if (letter === "R") {
        hasR = true;
        rVal = value * unitScale;
      } else if (letter === "P") {
        if (value < 0) {
          throw new GcodeParseError(`暂停参数 P 不能为负（P${value}）`, { lineNo, rawLine });
        }
      }
    }

    if (hasK) {
      throw new GcodeParseError("XY 平面（G17）不支持 Z 轴圆弧偏移 K", { lineNo, rawLine });
    }
    if (!isDwell && seenS !== null) {
      modalS = seenS;
    }
    if (lineMotion !== null) {
      motionMode = lineMotion;
    }

    if (isG92) {
      const headX = workX + g92OffX;
      const headY = workY + g92OffY;
      const headZ = workZ + g92OffZ;
      if (coords.X !== undefined) workX = coords.X;
      if (coords.Y !== undefined) workY = coords.Y;
      if (coords.Z !== undefined) workZ = coords.Z;
      g92OffX = headX - workX;
      g92OffY = headY - workY;
      g92OffZ = headZ - workZ;
      if (initialG92 === null) {
        initialG92 = { x: workX, y: workY, z: workZ };
      }
      if (lineEndProgram) programEnded = true;
      continue;
    }

    if (isDwell) {
      if (lineEndProgram) programEnded = true;
      continue;
    }

    const hasAxis = coords.X !== undefined || coords.Y !== undefined || coords.Z !== undefined;
    const hasArcParam = hasI || hasJ || hasR;
    if (!hasAxis && !hasArcParam) {
      if (lineEndProgram) programEnded = true;
      continue;
    }

    const startWX = workX;
    const startWY = workY;
    const startWZ = workZ;
    let nextWX = workX;
    let nextWY = workY;
    let nextWZ = workZ;
    if (distanceMode === "G90") {
      if (coords.X !== undefined) nextWX = coords.X;
      if (coords.Y !== undefined) nextWY = coords.Y;
      if (coords.Z !== undefined) nextWZ = coords.Z;
    } else {
      if (coords.X !== undefined) nextWX += coords.X;
      if (coords.Y !== undefined) nextWY += coords.Y;
      if (coords.Z !== undefined) nextWZ += coords.Z;
    }

    const startHX = startWX + g92OffX;
    const startHY = startWY + g92OffY;
    const nextHX = nextWX + g92OffX;
    const nextHY = nextWY + g92OffY;

    workX = nextWX;
    workY = nextWY;
    workZ = nextWZ;

    const isLaserActive = (spindleMode === "M3" || spindleMode === "M4") && modalS > 0;
    const isCuttingMotion = motionMode === "G1" || motionMode === "G2" || motionMode === "G3";
    const laserOn = isCuttingMotion && isLaserActive;

    if (motionMode === "G2" || motionMode === "G3") {
      hasArcs = true;
      const pts = discretizeArc({
        x1: startWX,
        y1: startWY,
        x2: nextWX,
        y2: nextWY,
        clockwise: motionMode === "G2",
        hasI,
        hasJ,
        iVal,
        jVal,
        hasR,
        rVal,
        arcAbsCenter,
        maxChordErrorMm,
        lineNo,
        rawLine,
      });
      for (let k = 0; k < pts.length - 1; k += 1) {
        const [wx1, wy1] = pts[k];
        const [wx2, wy2] = pts[k + 1];
        const lenMm = Math.hypot(wx2 - wx1, wy2 - wy1);
        if (lenMm <= 1e-9) continue;
        if (laserOn) {
          segments.push({
            x1: wx1 + g92OffX,
            y1: wy1 + g92OffY,
            x2: wx2 + g92OffX,
            y2: wy2 + g92OffY,
            wx1,
            wy1,
            wx2,
            wy2,
            s: modalS,
            mode: motionMode,
            spindle: spindleMode,
            lineNo,
            lengthMm: lenMm,
          });
          totalBurnLengthMm += lenMm;
          if (modalS < minS) minS = modalS;
          if (modalS > maxS) maxS = modalS;
        } else {
          coastCount += 1;
          totalTravelLengthMm += lenMm;
        }
      }
    } else {
      const lenMm = Math.hypot(nextHX - startHX, nextHY - startHY);
      if (lenMm > 1e-9) {
        if (laserOn) {
          segments.push({
            x1: startHX,
            y1: startHY,
            x2: nextHX,
            y2: nextHY,
            wx1: startWX,
            wy1: startWY,
            wx2: nextWX,
            wy2: nextWY,
            s: modalS,
            mode: motionMode,
            spindle: spindleMode,
            lineNo,
            lengthMm: lenMm,
          });
          totalBurnLengthMm += lenMm;
          if (modalS < minS) minS = modalS;
          if (modalS > maxS) maxS = modalS;
        } else {
          if (motionMode === "G0") rapidCount += 1;
          else coastCount += 1;
          totalTravelLengthMm += lenMm;
        }
      }
    }

    if (lineEndProgram) programEnded = true;
  }

  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  let wMinX = Infinity;
  let wMinY = Infinity;
  let wMaxX = -Infinity;
  let wMaxY = -Infinity;

  for (const seg of segments) {
    if (seg.x1 < minX) minX = seg.x1;
    if (seg.x2 < minX) minX = seg.x2;
    if (seg.x1 > maxX) maxX = seg.x1;
    if (seg.x2 > maxX) maxX = seg.x2;
    if (seg.y1 < minY) minY = seg.y1;
    if (seg.y2 < minY) minY = seg.y2;
    if (seg.y1 > maxY) maxY = seg.y1;
    if (seg.y2 > maxY) maxY = seg.y2;

    if (seg.wx1 < wMinX) wMinX = seg.wx1;
    if (seg.wx2 < wMinX) wMinX = seg.wx2;
    if (seg.wx1 > wMaxX) wMaxX = seg.wx1;
    if (seg.wx2 > wMaxX) wMaxX = seg.wx2;
    if (seg.wy1 < wMinY) wMinY = seg.wy1;
    if (seg.wy2 < wMinY) wMinY = seg.wy2;
    if (seg.wy1 > wMaxY) wMaxY = seg.wy1;
    if (seg.wy2 > wMaxY) wMaxY = seg.wy2;
  }

  const bounds = segments.length > 0
    ? { minX, minY, maxX, maxY, width: maxX - minX, height: maxY - minY }
    : null;
  const workBounds = segments.length > 0
    ? { minX: wMinX, minY: wMinY, maxX: wMaxX, maxY: wMaxY, width: wMaxX - wMinX, height: wMaxY - wMinY }
    : null;

  return {
    segments,
    initialG92: initialG92 || { x: 0, y: 0, z: 0 },
    bounds,
    workBounds,
    stats: {
      totalLines: rawLines.length,
      nonEmptyLines,
      burnSegmentCount: segments.length,
      totalBurnLengthMm,
      totalTravelLengthMm,
      rapidCount,
      coastCount,
      minS: Number.isFinite(minS) ? minS : null,
      maxS: segments.length > 0 ? maxS : null,
      finalUnits: unitScale === 25.4 ? "inch" : "mm",
      finalFeedRateMmMin: feedRate || null,
      hasArcs,
      programEnded,
    },
  };
}
