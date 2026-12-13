// 规范二进制数字孪生刀路包（MTPB v1）解码器与零正则单遍紧缩 G-code 解析器。
// - decodeTwinBundle: 零拷贝视图解析后端 /api/twin/bundle 返回的 MTPB v1 字节流（光栅位图掩码 / 矢量 SoA）。
// - parseGcodeCompact: 纯 ASCII charCodeAt 单遍扫描，零正则、零整文 split("\n")，对高密度水平光栅自动折叠为紧凑掩码。

import { formatLayerSummaryRows } from "../jobSummaryView.js";

export const MTPB_MAGIC = "MTPB";
export const MTPB_VERSION = 1;
export const MTPB_HEADER_BYTES = 96;

export const MTPB_FLAG_HAS_RASTER = 1 << 0;
export const MTPB_FLAG_HAS_VECTOR = 1 << 1;
export const MTPB_FLAG_USES_AIR_ASSIST = 1 << 2;

export const MTPB_MASK_NONE = 0;
export const MTPB_MASK_1BIT = 1;
export const MTPB_MASK_U8 = 2;

const DEFAULT_TRAVEL_RATE_MM_MIN = 3000;
const DEFAULT_FEED_RATE_MM_MIN = 1200;
const DEFAULT_POWER_SCALE = 1000;
const MAX_AUTO_RASTER_DIM = 4096;
/** 头部光栅尺寸上限：单边与总像素，防止畸形 / 恶意包让 `new Uint8Array(w * h)` 吃光内存（u8 掩码每像素 1 字节）。 */
export const MTPB_MAX_RASTER_SIDE = 16384;
export const MTPB_MAX_RASTER_PIXELS = 1 << 27;

/** 向上取整到 4 的倍数。头部字段是 u32，不能用 `(n + 3) & ~3`：32 位位运算在 n ≥ 2^31 - 3 时溢出成负数或 0，会让越界校验失效。 */
export function align4(n) {
  return Math.ceil(n / 4) * 4;
}

function clamp(v, min, max) {
  return v < min ? min : v > max ? max : v;
}

/** 检查一段 ArrayBuffer / Uint8Array 是否以合法的 `MTPB` v1 头部开头。 */
export function isMtpbBuffer(input) {
  const bytes = input instanceof Uint8Array
    ? input
    : input instanceof ArrayBuffer
      ? new Uint8Array(input)
      : ArrayBuffer.isView(input)
        ? new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
        : null;
  if (!bytes || bytes.byteLength < MTPB_HEADER_BYTES) return false;
  return (
    bytes[0] === 0x4d && // 'M'
    bytes[1] === 0x54 && // 'T'
    bytes[2] === 0x50 && // 'P'
    bytes[3] === 0x42    // 'B'
  );
}

/**
 * 解码后端返回的 `MTPB` v1 二进制刀路包，产出与 `parseGcodeToolpath` 兼容的统一轨迹对象。
 * 矢量负载采用 4 字节对齐 TypedArray 零拷贝视图，光栅 1-bit 位图展开为 `Uint8Array(w * h)` 供 WebGL `RedFormat` `DataTexture` 直传。
 */
export function decodeTwinBundle(input, options = {}) {
  const rawBytes = input instanceof Uint8Array
    ? input
    : input instanceof ArrayBuffer
      ? new Uint8Array(input)
      : ArrayBuffer.isView(input)
        ? new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
        : null;
  if (!rawBytes || !isMtpbBuffer(rawBytes)) {
    throw new Error("无效的 MTPB 二进制刀路包");
  }
  // 确保 TypedArray 视图起始偏移 4 字节对齐
  const alignedBytes = rawBytes.byteOffset % 4 === 0
    ? rawBytes
    : new Uint8Array(rawBytes.slice().buffer);
  const buf = alignedBytes.buffer;
  const base = alignedBytes.byteOffset;
  const byteLength = alignedBytes.byteLength;
  const dv = new DataView(buf, base, byteLength);

  const version = dv.getUint32(4, true);
  if (version !== MTPB_VERSION) {
    throw new Error(`不支持的 MTPB 版本: ${version}`);
  }
  const flags = dv.getUint32(8, true);
  const hasRaster = (flags & MTPB_FLAG_HAS_RASTER) !== 0;
  const hasVector = (flags & MTPB_FLAG_HAS_VECTOR) !== 0;
  const usesAirAssist = (flags & MTPB_FLAG_USES_AIR_ASSIST) !== 0;

  const totalLines = dv.getUint32(12, true);
  const laserLineCount = dv.getUint32(16, true);
  const powerScale = dv.getFloat32(20, true) || DEFAULT_POWER_SCALE;

  const minX = dv.getFloat32(24, true);
  const maxX = dv.getFloat32(28, true);
  const minY = dv.getFloat32(32, true);
  const maxY = dv.getFloat32(36, true);
  const minZ = dv.getFloat32(40, true);
  const maxZ = dv.getFloat32(44, true);

  const totalLengthMm = dv.getFloat32(48, true);
  const rapidLengthMm = dv.getFloat32(52, true);
  const cutLengthMm = dv.getFloat32(56, true);
  const estimatedSeconds = dv.getFloat32(60, true);
  const cutSeconds = dv.getFloat32(64, true);
  const rapidSeconds = dv.getFloat32(68, true);

  const vecSegCount = dv.getUint32(72, true);
  const rasterWidth = dv.getUint32(76, true);
  const rasterHeight = dv.getUint32(80, true);
  const rasterRowCount = dv.getUint32(84, true);
  const rasterMaskEncoding = dv.getUint32(88, true);
  const rasterMaskByteLen = dv.getUint32(92, true);

  let offset = MTPB_HEADER_BYTES;
  let raster = null;
  if (hasRaster && rasterWidth > 0 && rasterHeight > 0 && rasterRowCount > 0) {
    if (rasterWidth > MTPB_MAX_RASTER_SIDE || rasterHeight > MTPB_MAX_RASTER_SIDE) {
      throw new Error(`MTPB 光栅尺寸 ${rasterWidth}x${rasterHeight} 超过单边上限 ${MTPB_MAX_RASTER_SIDE}`);
    }
    if (rasterWidth * rasterHeight > MTPB_MAX_RASTER_PIXELS) {
      throw new Error(`MTPB 光栅像素数 ${rasterWidth * rasterHeight} 超过上限 ${MTPB_MAX_RASTER_PIXELS}`);
    }
    if (rasterMaskEncoding === MTPB_MASK_1BIT && rasterMaskByteLen < Math.ceil((rasterWidth * rasterHeight) / 8)) {
      throw new Error("MTPB 1-bit 光栅掩码字节数不足");
    }
    const needRasterBytes = 32 + rasterRowCount * 32 + align4(rasterMaskByteLen);
    if (offset + needRasterBytes > byteLength) {
      throw new Error("MTPB 光栅段长度越界");
    }
    const originXMm = dv.getFloat32(offset, true);
    const originYMm = dv.getFloat32(offset + 4, true);
    const widthMm = dv.getFloat32(offset + 8, true);
    const heightMm = dv.getFloat32(offset + 12, true);
    const pixelSizeMm = dv.getFloat32(offset + 16, true);
    const powerRatio = dv.getFloat32(offset + 20, true);
    const feedRate = dv.getFloat32(offset + 24, true);
    const passes = Math.max(1, Math.round(dv.getFloat32(offset + 28, true)));
    offset += 32;

    const yMm = new Float32Array(rasterRowCount);
    const xStartMm = new Float32Array(rasterRowCount);
    const xEndMm = new Float32Array(rasterRowCount);
    const cumSecStart = new Float32Array(rasterRowCount);
    const cumSecEnd = new Float32Array(rasterRowCount);
    const gridRow = new Uint32Array(rasterRowCount);
    const lineStart = new Uint32Array(rasterRowCount);
    const lineEnd = new Uint32Array(rasterRowCount);
    const reverse = new Uint8Array(rasterRowCount);

    for (let i = 0; i < rasterRowCount; i++) {
      const ro = offset + i * 32;
      yMm[i] = dv.getFloat32(ro, true);
      xStartMm[i] = dv.getFloat32(ro + 4, true);
      xEndMm[i] = dv.getFloat32(ro + 8, true);
      cumSecStart[i] = dv.getFloat32(ro + 12, true);
      cumSecEnd[i] = dv.getFloat32(ro + 16, true);
      gridRow[i] = dv.getUint32(ro + 20, true);
      lineStart[i] = dv.getUint32(ro + 24, true);
      const packedEnd = dv.getUint32(ro + 28, true);
      lineEnd[i] = packedEnd & 0x7fffffff;
      reverse[i] = (packedEnd >>> 31) & 1;
    }
    offset += rasterRowCount * 32;

    const pixelCount = rasterWidth * rasterHeight;
    let maskU8;
    if (rasterMaskEncoding === MTPB_MASK_1BIT) {
      maskU8 = new Uint8Array(pixelCount);
      const pByte = clamp(Math.round((powerRatio > 0 ? powerRatio : 0.7) * 255), 1, 255);
      const packed = new Uint8Array(buf, base + offset, rasterMaskByteLen);
      let dst = 0;
      const fullBytes = pixelCount >> 3;
      for (let b = 0; b < fullBytes; b++) {
        const byte = packed[b];
        if (byte === 0) {
          dst += 8;
          continue;
        }
        if (byte & 1) maskU8[dst] = pByte;
        if (byte & 2) maskU8[dst + 1] = pByte;
        if (byte & 4) maskU8[dst + 2] = pByte;
        if (byte & 8) maskU8[dst + 3] = pByte;
        if (byte & 16) maskU8[dst + 4] = pByte;
        if (byte & 32) maskU8[dst + 5] = pByte;
        if (byte & 64) maskU8[dst + 6] = pByte;
        if (byte & 128) maskU8[dst + 7] = pByte;
        dst += 8;
      }
      if (dst < pixelCount && fullBytes < packed.length) {
        const byte = packed[fullBytes];
        for (let bit = 0; dst < pixelCount; bit++, dst++) {
          if (byte & (1 << bit)) maskU8[dst] = pByte;
        }
      }
    } else if (rasterMaskEncoding === MTPB_MASK_U8) {
      maskU8 = new Uint8Array(buf, base + offset, Math.min(pixelCount, rasterMaskByteLen));
      if (maskU8.length < pixelCount) {
        const padded = new Uint8Array(pixelCount);
        padded.set(maskU8);
        maskU8 = padded;
      }
    } else {
      maskU8 = new Uint8Array(pixelCount);
    }
    offset += align4(rasterMaskByteLen);

    raster = {
      width: rasterWidth,
      height: rasterHeight,
      originXMm,
      originYMm,
      widthMm,
      heightMm,
      pixelSizeMm,
      powerRatio,
      feedRate,
      passes,
      maskU8,
      rows: {
        count: rasterRowCount,
        yMm,
        xStartMm,
        xEndMm,
        cumSecStart,
        cumSecEnd,
        gridRow,
        lineStart,
        lineEnd,
        reverse,
      },
    };
  }

  let packed = null;
  if (hasVector && vecSegCount > 0) {
    const needVecBytes = vecSegCount * (6 * 4 + 4 + 4 + 4 + 4) + align4(vecSegCount) * 2;
    if (offset + needVecBytes > byteLength) {
      throw new Error("MTPB 矢量段长度越界");
    }
    const endpoints = new Float32Array(buf, base + offset, vecSegCount * 6);
    offset += vecSegCount * 6 * 4;
    const cumSec = new Float32Array(buf, base + offset, vecSegCount);
    offset += vecSegCount * 4;
    const cumLen = new Float32Array(buf, base + offset, vecSegCount);
    offset += vecSegCount * 4;
    const lineNum = new Uint32Array(buf, base + offset, vecSegCount);
    offset += vecSegCount * 4;
    const feedRate = new Float32Array(buf, base + offset, vecSegCount);
    offset += vecSegCount * 4;
    const powerU8 = new Uint8Array(buf, base + offset, vecSegCount);
    offset += align4(vecSegCount);
    const flagsU8 = new Uint8Array(buf, base + offset, vecSegCount);
    packed = {
      count: vecSegCount,
      endpoints,
      cumSec,
      cumLen,
      lineNum,
      feedRate,
      powerU8,
      flagsU8,
    };
  }

  const resolvedLayers = formatLayerSummaryRows(options.layers);
  return {
    kind: "bundle",
    totalLines,
    laserLineCount,
    raster,
    packed,
    segments: [],
    layers: resolvedLayers,
    usesAirAssist,
    bounds: {
      minX,
      maxX,
      minY,
      maxY,
      minZ,
      maxZ,
      widthMm: Math.max(0, maxX - minX),
      heightMm: Math.max(0, maxY - minY),
    },
    totalLengthMm,
    rapidLengthMm,
    cutLengthMm,
    estimatedSeconds,
    cutSeconds,
    rapidSeconds,
    powerScale,
  };
}

// =========================================================================
// 单遍零正则紧缩 G-code 解析器（用于本地导入大文件或 /api/twin/bundle 回退）
// =========================================================================

const LAYER_COMMENT_RE = /^;\s*LAYER\s+(\d+)\/(\d+)\s+(image|engrave|cut)\b(.*)$/i;

function parseLayerCommentHeader(trimmed, powerScale) {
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

function growF32(arr, nextCap) {
  const out = new Float32Array(nextCap);
  out.set(arr);
  return out;
}

function growU32(arr, nextCap) {
  const out = new Uint32Array(nextCap);
  out.set(arr);
  return out;
}

function growU8(arr, nextCap) {
  const out = new Uint8Array(nextCap);
  out.set(arr);
  return out;
}

function estimateExactRasterPitch(sortedYs) {
  let minDy = Infinity;
  for (let i = 1; i < sortedYs.length; i++) {
    const dy = sortedYs[i] - sortedYs[i - 1];
    if (dy > 1e-4 && dy < minDy) minDy = dy;
  }
  if (!(Number.isFinite(minDy) && minDy >= 0.02 && minDy <= 2.0)) return null;

  let sumDy = 0;
  let cntDy = 0;
  const singleStepCap = minDy * 1.35;
  for (let i = 1; i < sortedYs.length; i++) {
    const dy = sortedYs[i] - sortedYs[i - 1];
    if (dy > 1e-4 && dy <= singleStepCap) {
      sumDy += dy;
      cntDy += 1;
    }
  }
  if (cntDy === 0) return null;
  const estStep = sumDy / cntDy;
  const y0 = sortedYs[0];
  const span = sortedYs[sortedYs.length - 1] - y0;
  const approxSteps = span / estStep;
  const roundedSteps = Math.round(approxSteps);
  const refined = roundedSteps >= 1 && Math.abs(approxSteps - roundedSteps) <= 0.25
    ? span / roundedSteps
    : estStep;

  const fitsGrid = (pitch) => {
    if (!(pitch >= 0.02 && pitch <= 2.0)) return false;
    for (let i = 0; i < sortedYs.length; i++) {
      const pos = (sortedYs[i] - y0) / pitch;
      if (Math.abs(pos - Math.round(pos)) > 0.15) return false;
    }
    return true;
  };
  if (fitsGrid(refined)) return refined;
  if (fitsGrid(estStep)) return estStep;
  return null;
}

function verifyBottomUpPasses(gridRow, rowCount) {
  if (rowCount < 16) return null;
  let passLen = 0;
  let curStart = 0;
  let passCount = 1;
  for (let i = 1; i < rowCount; i++) {
    const prevGr = gridRow[i - 1];
    const curGr = gridRow[i];
    if (curGr > prevGr) continue;
    if (curGr === prevGr) return null;
    const finishedLen = i - curStart;
    if (finishedLen < 16 || curGr !== gridRow[0]) return null;
    if (passLen === 0) passLen = finishedLen;
    else if (passLen !== finishedLen) return null;
    curStart = i;
    passCount += 1;
  }
  const lastLen = rowCount - curStart;
  const expectedLen = passLen || lastLen;
  if (expectedLen < 16 || lastLen !== expectedLen) return null;
  for (let p = 1; p < passCount; p++) {
    const off = p * expectedLen;
    for (let k = 0; k < expectedLen; k++) {
      if (gridRow[off + k] !== gridRow[k]) return null;
    }
  }
  return passCount;
}

function tryFoldCompactVectorToRaster(packed, burnBounds, uniformPower, firstPowerU8) {
  const { minX: bminX, maxX: bmaxX, minY: bminY, maxY: bmaxY } = burnBounds;
  if (!(Number.isFinite(bminX) && bmaxX > bminX && Number.isFinite(bminY) && bmaxY > bminY)) {
    return null;
  }
  const n = packed.count;
  const { endpoints, cumSec, lineNum, feedRate, powerU8, flagsU8 } = packed;

  const distinctYs = [];
  let lastY = NaN;
  for (let i = 0; i < n; i++) {
    if ((flagsU8[i] & 1) === 0) continue;
    const y = endpoints[i * 6 + 1];
    if (!Number.isFinite(lastY) || Math.abs(y - lastY) > 1e-4) {
      distinctYs.push(y);
      lastY = y;
    }
  }
  if (distinctYs.length < 16) return null;
  distinctYs.sort((a, b) => a - b);
  const sortedYs = [distinctYs[0]];
  for (let i = 1; i < distinctYs.length; i++) {
    if (distinctYs[i] - sortedYs[sortedYs.length - 1] > 1e-4) {
      sortedYs.push(distinctYs[i]);
    }
  }
  if (sortedYs.length < 16) return null;

  const pixel = estimateExactRasterPitch(sortedYs);
  if (!pixel) return null;

  const gridW = Math.max(1, Math.ceil((bmaxX - bminX) / pixel));
  const gridH = Math.max(0, Math.round((bmaxY - bminY) / pixel)) + 1;
  if (gridW <= 0 || gridH <= 0 || gridW > MAX_AUTO_RASTER_DIM || gridH > MAX_AUTO_RASTER_DIM) {
    return null;
  }

  const maskU8 = new Uint8Array(gridW * gridH);
  let rowCap = Math.max(64, sortedYs.length * 2);
  let rowCount = 0;
  let yMm = new Float32Array(rowCap);
  let xStartMm = new Float32Array(rowCap);
  let xEndMm = new Float32Array(rowCap);
  let cumSecStart = new Float32Array(rowCap);
  let cumSecEnd = new Float32Array(rowCap);
  let gridRow = new Uint32Array(rowCap);
  let lineStart = new Uint32Array(rowCap);
  let lineEnd = new Uint32Array(rowCap);
  let reverse = new Uint8Array(rowCap);

  let hasCur = false;
  let cHasCut = false;
  let cY = 0;
  let cX0 = 0;
  let cX1 = 0;
  let cSec0 = 0;
  let cSec1 = 0;
  let cGr = 0;
  let cL0 = 0;
  let cL1 = 0;
  let cRev = 0;
  let mainFeed = DEFAULT_FEED_RATE_MM_MIN;

  const flushCur = () => {
    if (!hasCur) return;
    if (cHasCut) {
      if (rowCount >= rowCap) {
        rowCap *= 2;
        yMm = growF32(yMm, rowCap);
        xStartMm = growF32(xStartMm, rowCap);
        xEndMm = growF32(xEndMm, rowCap);
        cumSecStart = growF32(cumSecStart, rowCap);
        cumSecEnd = growF32(cumSecEnd, rowCap);
        gridRow = growU32(gridRow, rowCap);
        lineStart = growU32(lineStart, rowCap);
        lineEnd = growU32(lineEnd, rowCap);
        reverse = growU8(reverse, rowCap);
      }
      yMm[rowCount] = cY;
      xStartMm[rowCount] = cX0;
      xEndMm[rowCount] = cX1;
      cumSecStart[rowCount] = cSec0;
      cumSecEnd[rowCount] = cSec1;
      gridRow[rowCount] = cGr;
      lineStart[rowCount] = cL0;
      lineEnd[rowCount] = cL1;
      reverse[rowCount] = cRev;
      rowCount += 1;
    }
    hasCur = false;
    cHasCut = false;
  };

  const pFixed = clamp(firstPowerU8 || 200, 1, 255);
  const invPixel = 1 / pixel;
  for (let i = 0; i < n; i++) {
    const fl = flagsU8[i];
    const isCut = (fl & 1) !== 0;
    const isG1 = (fl & 2) !== 0;
    const base6 = i * 6;
    const x0 = endpoints[base6];
    const y0 = endpoints[base6 + 1];
    const x1 = endpoints[base6 + 3];
    const y1 = endpoints[base6 + 4];
    const prevSec = i > 0 ? cumSec[i - 1] : 0;
    const sec = cumSec[i];
    const line = lineNum[i];

    if (isCut) {
      mainFeed = feedRate[i];
      const gr = clamp(Math.round((y0 - bminY) * invPixel), 0, gridH - 1);
      const lo = clamp(Math.floor((Math.min(x0, x1) - bminX) * invPixel), 0, gridW);
      const hi = clamp(Math.ceil((Math.max(x0, x1) - bminX) * invPixel), 0, gridW);
      const rowOff = gr * gridW;
      const pv = uniformPower ? pFixed : (powerU8[i] || pFixed);
      for (let col = lo; col < hi; col++) {
        if (pv > maskU8[rowOff + col]) maskU8[rowOff + col] = pv;
      }
    }

    if (isG1 && Math.abs(y1 - y0) <= 1e-4) {
      const gr = clamp(Math.round((y0 - bminY) * invPixel), 0, gridH - 1);
      if (hasCur && Math.abs(cY - y0) <= 1e-4) {
        if ((cX1 - cX0) * (x1 - x0) < -1e-6) {
          return null;
        }
        cX1 = x1;
        cSec1 = sec;
        cL1 = line;
        cRev = cX1 < cX0 ? 1 : 0;
        if (isCut) cHasCut = true;
      } else {
        flushCur();
        hasCur = true;
        cHasCut = isCut;
        cY = y0;
        cX0 = x0;
        cX1 = x1;
        cSec0 = prevSec;
        cSec1 = sec;
        cGr = gr;
        cL0 = line;
        cL1 = line;
        cRev = x1 < x0 ? 1 : 0;
      }
    } else {
      flushCur();
    }
  }
  flushCur();
  const passes = verifyBottomUpPasses(gridRow, rowCount);
  if (!passes) return null;

  return {
    width: gridW,
    height: gridH,
    originXMm: bminX,
    originYMm: bminY,
    widthMm: gridW * pixel,
    heightMm: gridH * pixel,
    pixelSizeMm: pixel,
    powerRatio: pFixed / 255,
    feedRate: mainFeed,
    passes,
    maskU8,
    rows: {
      count: rowCount,
      yMm: yMm.subarray(0, rowCount),
      xStartMm: xStartMm.subarray(0, rowCount),
      xEndMm: xEndMm.subarray(0, rowCount),
      cumSecStart: cumSecStart.subarray(0, rowCount),
      cumSecEnd: cumSecEnd.subarray(0, rowCount),
      gridRow: gridRow.subarray(0, rowCount),
      lineStart: lineStart.subarray(0, rowCount),
      lineEnd: lineEnd.subarray(0, rowCount),
      reverse: reverse.subarray(0, rowCount),
    },
  };
}

const TWIN_ARC_TOLERANCE_MM = 0.02;
const MAX_TWIN_ARC_SEGMENTS = 360;
const MAX_TWIN_ARC_RAD = (10 * Math.PI) / 180;
export const TWIN_ARC_POINT_BUDGET = 4_000_000;

/**
 * G17（XY 平面）圆弧按弦高容差拆分为折线终点序列（不含起点、含终点），与后端 `preview::tessellate_arc` / `twin_bundle.rs` 完全同口径。
 */
export function tessellateTwinArc(sx, sy, ex, ey, ccw, rOpt, iMm, jMm, budgetState) {
  const dx = ex - sx;
  const dy = ey - sy;
  const samePoint = Math.abs(dx) < 1e-9 && Math.abs(dy) < 1e-9;
  let cx;
  let cy;
  if (rOpt !== null && rOpt !== undefined) {
    const chord = Math.hypot(dx, dy);
    if (samePoint || !Number.isFinite(rOpt) || rOpt === 0 || chord > 2 * Math.abs(rOpt) + 1e-6) {
      return null;
    }
    let h = -Math.sqrt(Math.max(0, 4 * rOpt * rOpt - chord * chord)) / chord;
    if (ccw) h = -h;
    if (rOpt < 0) h = -h;
    cx = sx + 0.5 * (dx - dy * h);
    cy = sy + 0.5 * (dy + dx * h);
  } else {
    cx = sx + iMm;
    cy = sy + jMm;
  }
  const radius = Math.hypot(sx - cx, sy - cy);
  if (!Number.isFinite(radius) || radius < 1e-9 || radius > 1e7) {
    return null;
  }
  const tau = Math.PI * 2;
  const a0 = Math.atan2(sy - cy, sx - cx);
  const a1 = Math.atan2(ey - cy, ex - cx);
  const remEuclid = (val, mod) => ((val % mod) + mod) % mod;
  const sweep = samePoint
    ? tau
    : ccw
      ? remEuclid(a1 - a0, tau)
      : remEuclid(a0 - a1, tau);
  const maxStep = radius > TWIN_ARC_TOLERANCE_MM
    ? Math.min(2 * Math.acos(1 - TWIN_ARC_TOLERANCE_MM / radius), MAX_TWIN_ARC_RAD)
    : MAX_TWIN_ARC_RAD;
  const segments = clamp(Math.ceil(sweep / maxStep), 1, MAX_TWIN_ARC_SEGMENTS);
  if (segments > budgetState.remaining) {
    return null;
  }
  budgetState.remaining -= segments;
  const direction = ccw ? 1 : -1;
  const points = new Array(segments);
  for (let step = 1; step < segments; step++) {
    const angle = a0 + (direction * sweep * step) / segments;
    points[step - 1] = [cx + radius * Math.cos(angle), cy + radius * Math.sin(angle)];
  }
  points[segments - 1] = [ex, ey];
  return points;
}

/**
 * 行首允许跳过的字符：`<= 0x20` 的空白与控制字节，以及全角空格（U+3000）等非 ASCII 空白。
 * 只用于行首（与后端 `for_each_firmware_word` 及小文件解析器 `twinState.js` 同口径），否则行首 `\u3000$J=...`
 * 在大文件里会漏过 `$` 判断、被当成普通 G-code 画出虚假轨迹；行中间的非 ASCII 空白不跳过（2026-12-12）。
 */
function isLeadingSkippable(text, idx, code) {
  return code <= 32 || (code >= 128 && /\s/.test(text[idx]));
}

/**
 * 跳过单行内 `[idx, limit)` 区间的 `<= 0x20` 空白/控制字节与非嵌套 `(...)` 括号注释；
 * 括号外遇到 `;` 或括号未闭合时直接跳到 `limit`，与固件及后端 `for_each_firmware_word` 同口径。
 */
function skipFirmwareWsAndParen(text, idx, limit) {
  let k = idx;
  while (k < limit) {
    const b = text.charCodeAt(k);
    if (b === 59) return limit; // ';'
    if (b <= 32) {
      k += 1;
    } else if (b === 40) {
      const close = text.indexOf(")", k + 1);
      if (close === -1 || close >= limit) return limit;
      k = close + 1;
    } else {
      break;
    }
  }
  return k;
}

/**
 * 零正则单遍紧缩解析 G-code 文本，输出统一 `{ kind: "bundle", raster, packed, ... }` 结构。
 * 不调用 `split("\n")`、不分配每段 JS 对象，适合任意规模 G-code（229 万行 ~50 ms / <35 MB）。
 */
export function parseGcodeCompact(gcodeText, options = {}) {
  const powerScale = Number(options.powerScale) > 0 ? Number(options.powerScale) : DEFAULT_POWER_SCALE;
  const metaLayers = formatLayerSummaryRows(options.layers);
  const text = typeof gcodeText === "string" ? gcodeText : "";
  const len = text.length;

  let distanceAbs = true;
  let unit = 1;
  let motion = 0; // 0=G0, 1=G1, 2=G2, 3=G3
  let xyPlane = true;
  const arcBudget = { remaining: TWIN_ARC_POINT_BUDGET };
  let spindle = 0; // 0=M5 off, 3=M3, 4=M4
  let coolant = 0; // 0=none, 1=M7, 2=M8
  let usesAirAssist = false;
  let curPower = 0;
  let curFeed = DEFAULT_FEED_RATE_MM_MIN;
  let x = 0;
  let y = 0;
  let z = 0;
  let ox = 0;
  let oy = 0;
  let oz = 0;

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
  let totalLines = 0;
  let preparedIdx = 0;
  const commentLayersRaw = [];
  let activeCommentLayerIdx = -1;

  let rasterEligible = true;
  let burnMinX = Infinity;
  let burnMaxX = -Infinity;
  let burnMinY = Infinity;
  let burnMaxY = -Infinity;
  let firstBurnPowerU8 = 0;
  let uniformBurnPower = true;

  let cap = clamp(Math.floor(len / 28), 64, 262144);
  let count = 0;
  let endpoints = new Float32Array(cap * 6);
  let cumSec = new Float32Array(cap);
  let cumLen = new Float32Array(cap);
  let lineNum = new Uint32Array(cap);
  let feedRate = new Float32Array(cap);
  let powerU8 = new Uint8Array(cap);
  let flagsU8 = new Uint8Array(cap);

  let pos = 0;
  while (pos < len) {
    let end = text.indexOf("\n", pos);
    if (end === -1) end = len;
    const lineEnd = end > pos && text.charCodeAt(end - 1) === 13 ? end - 1 : end;
    totalLines += 1;

    // 跳过前导空白与前导括号注释（避免 `(c) $J=...` 被误当普通 G-code 解析）
    let p = pos;
    let firstRawSemi = -1;
    while (p < lineEnd) {
      const c = text.charCodeAt(p);
      if (isLeadingSkippable(text, p, c)) {
        p += 1;
      } else if (c === 59) {
        firstRawSemi = p;
        break;
      } else if (c === 40) {
        const close = text.indexOf(")", p + 1);
        if (close === -1 || close >= lineEnd) {
          p = lineEnd;
          break;
        }
        p = close + 1;
      } else {
        break;
      }
    }

    if (firstRawSemi !== -1) {
      // ';' 注释行：仅检测 `; LAYER ...`（上限 15 层，与 MTPB 4-bit 槽位对齐，防恶意大文件刷爆元数据）
      if (lineEnd - firstRawSemi > 7 && commentLayersRaw.length < 15) {
        const parsedLayer = parseLayerCommentHeader(text.slice(firstRawSemi, lineEnd), powerScale);
        if (parsedLayer) {
          commentLayersRaw.push(parsedLayer);
          activeCommentLayerIdx = commentLayersRaw.length - 1;
        }
      }
    } else if (p < lineEnd) {
      const firstCh = text.charCodeAt(p);
      if (firstCh !== 36 && firstCh !== 37 && firstCh !== 91) {
        // 非 '$' / '%' / '['：单遍扫描词法字地址
        let hasAnyWord = false;
        let isG92 = false;
        let isG92Reset = false;
        let hasG20 = false;
        let hasG21 = false;
        let hasF = false;
        let hasX = false;
        let hasY = false;
        let hasZ = false;
        let hasI = false;
        let hasJ = false;
        let hasR = false;
        let valF = 0;
        let valX = 0;
        let valY = 0;
        let valZ = 0;
        let valI = 0;
        let valJ = 0;
        let valR = 0;

        while (p < lineEnd) {
          const ch = text.charCodeAt(p);
          if (ch === 59) break; // ';'
          if (ch === 40) {
            // '(' 跳过括号注释至首个 ')'
            const close = text.indexOf(")", p + 1);
            if (close === -1 || close >= lineEnd) break;
            p = close + 1;
            continue;
          }
          if (ch <= 32) {
            p += 1;
            continue;
          }
          // A-Z / a-z（与固件及后端 `for_each_firmware_word` 同口径：词内跳过空白与括号注释，不支持科学计数法，`e` 作新字母词）
          const upper = ch >= 97 && ch <= 122 ? ch - 32 : ch;
          if (upper >= 65 && upper <= 90) {
            p = skipFirmwareWsAndParen(text, p + 1, lineEnd);
            let sign = 1;
            if (p < lineEnd) {
              const sc = text.charCodeAt(p);
              if (sc === 45) {
                sign = -1;
                p = skipFirmwareWsAndParen(text, p + 1, lineEnd);
              } else if (sc === 43) {
                p = skipFirmwareWsAndParen(text, p + 1, lineEnd);
              }
            }
            let num = 0;
            let digits = 0;
            let sawDot = false;
            let scale = 0.1;
            while (p < lineEnd) {
              const c = text.charCodeAt(p);
              const dc = c - 48;
              if (dc >= 0 && dc <= 9) {
                if (!sawDot) {
                  num = num * 10 + dc;
                } else {
                  num += dc * scale;
                  scale *= 0.1;
                }
                digits += 1;
                p = skipFirmwareWsAndParen(text, p + 1, lineEnd);
              } else if (c === 46 && !sawDot) {
                sawDot = true;
                p = skipFirmwareWsAndParen(text, p + 1, lineEnd);
              } else {
                break;
              }
            }
            if (digits === 0 || !Number.isFinite(num)) continue;
            const value = sign * num;
            hasAnyWord = true;
            if (upper === 71) {
              // 'G'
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
            } else if (upper === 77) {
              // 'M'
              const code = Math.round(value);
              if (Math.abs(value - code) < 1e-9) {
                if (code === 3) {
                  spindle = 3;
                } else if (code === 4) {
                  spindle = 4;
                } else if (code === 5) {
                  // M5 只关主轴，已编程 S 值保留（再次 M3/M4 会恢复）
                  spindle = 0;
                } else if (code === 2 || code === 30) {
                  spindle = 0;
                  curPower = 0;
                  coolant = 0;
                } else if (code === 7) {
                  coolant = 1;
                  usesAirAssist = true;
                } else if (code === 8) {
                  coolant = 2;
                  usesAirAssist = true;
                } else if (code === 9) {
                  coolant = 0;
                }
              }
            } else if (upper === 83) {
              // 'S'：仅更新已编程功率，不自动解除 M5 或开启主轴
              curPower = value > 0 ? value : 0;
            } else if (upper === 70) {
              // 'F'
              if (value > 0) {
                hasF = true;
                valF = value;
              }
            } else if (upper === 73) {
              // 'I'
              hasI = true;
              valI = value;
            } else if (upper === 74) {
              // 'J'
              hasJ = true;
              valJ = value;
            } else if (upper === 82) {
              // 'R'
              hasR = true;
              valR = value;
            } else if (upper === 88) {
              // 'X'
              hasX = true;
              valX = value;
            } else if (upper === 89) {
              // 'Y'
              hasY = true;
              valY = value;
            } else if (upper === 90) {
              // 'Z'
              hasZ = true;
              valZ = value;
            }
          } else {
            p += 1;
          }
        }

        if (hasAnyWord) {
          const curPrepared = preparedIdx;
          preparedIdx += 1;
          if (hasG20) unit = 25.4;
          if (hasG21) unit = 1;
          if (hasF) curFeed = valF * unit;

          if (isG92Reset) {
            ox = 0;
            oy = 0;
            oz = 0;
          } else if (isG92) {
            if (hasX) ox = x - valX * unit;
            if (hasY) oy = y - valY * unit;
            if (hasZ) oz = z - valZ * unit;
            if (!hasX && !hasY && !hasZ) {
              ox = x;
              oy = y;
              oz = z;
            }
          } else {
            const endX = hasX ? (distanceAbs ? ox + valX * unit : x + valX * unit) : x;
            const endY = hasY ? (distanceAbs ? oy + valY * unit : y + valY * unit) : y;
            const endZ = hasZ ? (distanceAbs ? oz + valZ * unit : z + valZ * unit) : z;
            const isArc = motion === 2 || motion === 3;
            const motionG1 = motion !== 0;
            const arcWithoutEnd = isArc && (hasI || hasJ);

            if (hasX || hasY || hasZ || arcWithoutEnd) {
              const waypoints = isArc && xyPlane
                ? tessellateTwinArc(
                    x,
                    y,
                    endX,
                    endY,
                    motion === 3,
                    hasR ? valR * unit : null,
                    (hasI ? valI : 0) * unit,
                    (hasJ ? valJ : 0) * unit,
                    arcBudget,
                  )
                : null;
              const segCount = waypoints ? waypoints.length : 1;
              const startZ = z;
              let countedLine = false;

              let layerNibble = 15;
              if (metaLayers.length > 0) {
                let found = -1;
                for (let li = 0; li < metaLayers.length; li++) {
                  const row = metaLayers[li];
                  if (row.startLine !== null && row.endLine !== null && curPrepared >= row.startLine && curPrepared < row.endLine) {
                    found = li;
                    break;
                  }
                }
                if (found >= 0) layerNibble = Math.min(14, found);
                else if (metaLayers[0].startLine !== null && curPrepared < metaLayers[0].startLine) layerNibble = 0;
                else layerNibble = Math.min(14, metaLayers.length - 1);
              } else if (activeCommentLayerIdx >= 0) {
                layerNibble = Math.min(14, activeCommentLayerIdx);
              }

              for (let k = 0; k < segCount; k++) {
                const nextX = waypoints ? waypoints[k][0] : endX;
                const nextY = waypoints ? waypoints[k][1] : endY;
                const nextZ = k + 1 === segCount
                  ? endZ
                  : startZ + ((endZ - startZ) * (k + 1)) / segCount;
                const dx = nextX - x;
                const dy = nextY - y;
                const dz = nextZ - z;
                const segLen = Math.sqrt(dx * dx + dy * dy + dz * dz);
                if (segLen > 1e-6) {
                  const isCut = curPower > 0 && (spindle === 3 || (spindle === 4 && motionG1));
                  const effFeed = motionG1 ? curFeed : DEFAULT_TRAVEL_RATE_MM_MIN;
                  const dt = segLen / (Math.max(1, effFeed) / 60);

                  if (x < minX) minX = x;
                  if (nextX < minX) minX = nextX;
                  if (x > maxX) maxX = x;
                  if (nextX > maxX) maxX = nextX;
                  if (y < minY) minY = y;
                  if (nextY < minY) minY = nextY;
                  if (y > maxY) maxY = y;
                  if (nextY > maxY) maxY = nextY;
                  if (z < minZ) minZ = z;
                  if (nextZ < minZ) minZ = nextZ;
                  if (z > maxZ) maxZ = z;
                  if (nextZ > maxZ) maxZ = nextZ;

                  totalLengthMm += segLen;
                  let pU8 = 0;
                  if (isCut) {
                    cutLengthMm += segLen;
                    cutSeconds += dt;
                    if (!countedLine) {
                      laserLineCount += 1;
                      countedLine = true;
                    }
                    const pr = clamp(curPower / powerScale, 0, 1);
                    pU8 = clamp(Math.round(pr * 255), 1, 255);
                    if (firstBurnPowerU8 === 0) firstBurnPowerU8 = pU8;
                    else if (firstBurnPowerU8 !== pU8) uniformBurnPower = false;
                    if (isArc || Math.abs(dy) > 1e-4 || Math.abs(dz) > 1e-4 || Math.abs(z) > 1e-4) {
                      rasterEligible = false;
                    } else if (rasterEligible) {
                      const lx = x < nextX ? x : nextX;
                      const rx = x > nextX ? x : nextX;
                      if (lx < burnMinX) burnMinX = lx;
                      if (rx > burnMaxX) burnMaxX = rx;
                      if (y < burnMinY) burnMinY = y;
                      if (y > burnMaxY) burnMaxY = y;
                    }
                  } else {
                    rapidLengthMm += segLen;
                    rapidSeconds += dt;
                    if (Math.abs(dz) > 1e-4) rasterEligible = false;
                  }
                  totalSeconds += dt;

                  if (count >= cap) {
                    cap *= 2;
                    endpoints = growF32(endpoints, cap * 6);
                    cumSec = growF32(cumSec, cap);
                    cumLen = growF32(cumLen, cap);
                    lineNum = growU32(lineNum, cap);
                    feedRate = growF32(feedRate, cap);
                    powerU8 = growU8(powerU8, cap);
                    flagsU8 = growU8(flagsU8, cap);
                  }
                  const b6 = count * 6;
                  endpoints[b6] = x;
                  endpoints[b6 + 1] = y;
                  endpoints[b6 + 2] = z;
                  endpoints[b6 + 3] = nextX;
                  endpoints[b6 + 4] = nextY;
                  endpoints[b6 + 5] = nextZ;
                  cumSec[count] = totalSeconds;
                  cumLen[count] = totalLengthMm;
                  lineNum[count] = totalLines;
                  feedRate[count] = effFeed;
                  powerU8[count] = pU8;
                  flagsU8[count] =
                    (isCut ? 1 : 0) |
                    (motionG1 ? 2 : 0) |
                    ((coolant & 3) << 2) |
                    ((layerNibble & 15) << 4);
                  count += 1;
                }
                x = nextX;
                y = nextY;
                z = nextZ;
              }
              x = endX;
              y = endY;
              z = endZ;
            }
          }
        }
      }
    }

    pos = end + 1;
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

  const trimmedPacked = count > 0
    ? {
        count,
        endpoints: endpoints.subarray(0, count * 6),
        cumSec: cumSec.subarray(0, count),
        cumLen: cumLen.subarray(0, count),
        lineNum: lineNum.subarray(0, count),
        feedRate: feedRate.subarray(0, count),
        powerU8: powerU8.subarray(0, count),
        flagsU8: flagsU8.subarray(0, count),
      }
    : null;

  let raster = null;
  let packed = trimmedPacked;
  if (
    trimmedPacked &&
    rasterEligible &&
    laserLineCount >= 4000 &&
    !usesAirAssist &&
    resolvedLayers.length <= 1
  ) {
    const folded = tryFoldCompactVectorToRaster(
      trimmedPacked,
      { minX: burnMinX, maxX: burnMaxX, minY: burnMinY, maxY: burnMaxY },
      uniformBurnPower,
      firstBurnPowerU8,
    );
    if (folded) {
      raster = folded;
      packed = null;
    }
  }

  return {
    kind: "bundle",
    totalLines,
    laserLineCount,
    raster,
    packed,
    segments: [],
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
