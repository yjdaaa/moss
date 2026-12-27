// 数字孪生二进制光栅行表与紧凑矢量 SoA 位姿插值（按时间进度与行号定位）。
import {
  DEFAULT_POWER_SCALE,
  DEFAULT_TRAVEL_RATE_MM_MIN,
} from "../../twin/parseGcodeToolpath.js";

function clamp(val, min, max) {
  return Math.min(max, Math.max(min, val));
}

export function emptyPose(totalSec = 0) {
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

export function resolveRasterPoseAtProgress(toolpath, ratio) {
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

export function resolveRasterPoseAtLine(toolpath, lineNumber) {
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

export function resolvePackedPoseAtProgress(toolpath, ratio) {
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

export function resolvePackedPoseAtLine(toolpath, lineNumber) {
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
