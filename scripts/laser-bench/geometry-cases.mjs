// 激光图形几何比对内置用例集与独立参照物构建器（零外部版权素材、零第三方依赖）：
// - 画板基本图形（13 用例）：矩形、圆、旋转图形、圆角、带孔填充、重叠填充、重叠填充压白块、无描边底板、多图层先雕后切、白色遮挡(fill)、白色轮廓(outline)、白色切割(cut)、开放线条；
// - SVG 矢量（8 用例）：viewBox+毫米、嵌套变换、3层奇偶孔洞、贝塞尔曲线与圆弧、use/symbol、CSS 类样式、镜像变换、带孔切割；
// - 文字（2 用例）：含封闭孔汉字 + 不对称英文 "回R"（outline + fill），内置跨平台字体探测与 TTC 单面提取器；
// - 图片（2 用例）：不对称合成 PNG（阈值光栅 + 轮廓描边），独立从源图像素构建参照物。

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { encodeRgbaPng } from "./geometry-compare.mjs";

// ---------- 1. 画板解析几何（完全独立于 MOSS 后端，按 Excalidraw 与 api-contracts 公开规范计算） ----------

function classifyColor(value) {
  const s = String(value ?? "").trim();
  if (!s || s.toLowerCase() === "transparent") return "clear";
  if (s.toLowerCase() === "white") return "white";
  const hex = s.startsWith("#") ? s.slice(1) : s;
  if ((hex.length === 8 && hex.endsWith("00")) || (hex.length === 4 && hex.endsWith("0"))) return "clear";
  if (hex.length === 3 || hex.length === 4) {
    return hex.slice(0, 3).toLowerCase() === "fff" ? "white" : "ink";
  }
  if (hex.length === 6 || hex.length === 8) {
    const r = Number.parseInt(hex.slice(0, 2), 16);
    const g = Number.parseInt(hex.slice(2, 4), 16);
    const b = Number.parseInt(hex.slice(4, 6), 16);
    if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) {
      return (r > 245 && g > 245 && b > 245) ? "white" : "ink";
    }
  }
  return "ink";
}

function rotatePoints(pts, cx, cy, angle) {
  if (!angle || Math.abs(angle) < 1e-12) return pts;
  const c = Math.cos(angle);
  const s = Math.sin(angle);
  return pts.map(([x, y]) => {
    const dx = x - cx;
    const dy = y - cy;
    return [cx + dx * c - dy * s, cy + dx * s + dy * c];
  });
}

function sampleQuadBezier(p0, p1, p2, steps = 24) {
  const out = [];
  for (let i = 1; i <= steps; i += 1) {
    const t = i / steps;
    const u = 1 - t;
    out.push([
      u * u * p0[0] + 2 * u * t * p1[0] + t * t * p2[0],
      u * u * p0[1] + 2 * u * t * p1[1] + t * t * p2[1],
    ]);
  }
  return out;
}

function cornerRadiusOf(side, roundness) {
  if (!roundness || typeof roundness !== "object") return 0;
  if (roundness.type === 1 || roundness.type === 2) return side * 0.25;
  if (roundness.type === 3) {
    const limit = typeof roundness.value === "number" && roundness.value >= 0 ? roundness.value : 32;
    return Math.min(side * 0.25, limit);
  }
  return 0;
}

function analyticElementPaths(el) {
  if (el.isDeleted || (typeof el.opacity === "number" && el.opacity <= 0)) return null;
  const x = Number(el.x) || 0;
  const y = Number(el.y) || 0;
  const w = Number(el.width) || 0;
  const h = Number(el.height) || 0;
  const angle = Number(el.angle) || 0;
  const strokeWidth = typeof el.strokeWidth === "number" ? el.strokeWidth : 2;
  const stroke = strokeWidth > 0 ? classifyColor(el.strokeColor) : "clear";
  const fill = classifyColor(el.backgroundColor);

  if (el.type === "rectangle") {
    const x0 = Math.min(x, x + w);
    const y0 = Math.min(y, y + h);
    const aw = Math.abs(w);
    const ah = Math.abs(h);
    const r = cornerRadiusOf(Math.min(aw, ah), el.roundness);
    let ring;
    if (r > 0) {
      const x1 = x0 + aw;
      const y1 = y0 + ah;
      ring = [
        [x0 + r, y0],
        [x1 - r, y0],
        ...sampleQuadBezier([x1 - r, y0], [x1, y0], [x1, y0 + r]),
        [x1, y1 - r],
        ...sampleQuadBezier([x1, y1 - r], [x1, y1], [x1 - r, y1]),
        [x0 + r, y1],
        ...sampleQuadBezier([x0 + r, y1], [x0, y1], [x0, y1 - r]),
        [x0, y0 + r],
        ...sampleQuadBezier([x0, y0 + r], [x0, y0], [x0 + r, y0]),
      ];
    } else {
      ring = [[x0, y0], [x0 + aw, y0], [x0 + aw, y0 + ah], [x0, y0 + ah], [x0, y0]];
    }
    return {
      closed: true,
      points: rotatePoints(ring, x0 + aw / 2, y0 + ah / 2, angle),
      stroke,
      fill,
      strokeWidth,
    };
  }

  if (el.type === "ellipse") {
    const x0 = Math.min(x, x + w);
    const y0 = Math.min(y, y + h);
    const aw = Math.abs(w);
    const ah = Math.abs(h);
    const cx = x0 + aw / 2;
    const cy = y0 + ah / 2;
    const steps = 360;
    const ring = [];
    for (let i = 0; i <= steps; i += 1) {
      const a = (i / steps) * Math.PI * 2;
      ring.push([cx + (aw / 2) * Math.cos(a), cy + (ah / 2) * Math.sin(a)]);
    }
    return {
      closed: true,
      points: rotatePoints(ring, cx, cy, angle),
      stroke,
      fill,
      strokeWidth,
    };
  }

  if (el.type === "line" || el.type === "freedraw") {
    const pts = (el.points || []).map(([px, py]) => [x + px, y + py]);
    if (pts.length < 2) return null;
    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    for (const [px, py] of pts) {
      if (px < minX) minX = px;
      if (px > maxX) maxX = px;
      if (py < minY) minY = py;
      if (py > maxY) maxY = py;
    }
    const rotated = rotatePoints(pts, (minX + maxX) / 2, (minY + maxY) / 2, angle);
    const first = rotated[0];
    const last = rotated[rotated.length - 1];
    const closed = el.type === "line" && rotated.length > 2 && Math.hypot(first[0] - last[0], first[1] - last[1]) < 1e-6;
    return {
      closed,
      points: rotated,
      stroke,
      fill,
      strokeWidth: el.type === "freedraw" ? strokeWidth * 5 : strokeWidth,
    };
  }
  return null;
}

function pointInPolygon2D(px, py, ring) {
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i, i += 1) {
    const [xi, yi] = ring[i];
    const [xj, yj] = ring[j];
    if ((yi > py) !== (yj > py) && px < ((xj - xi) * (py - yi)) / (yj - yi) + xi) {
      inside = !inside;
    }
  }
  return inside;
}

function ringsOverlapSimple(ringA, ringB) {
  // 检查顶点互相包含或线段相交（足够覆盖解析多边形测试场景）
  for (const [x, y] of ringA) if (pointInPolygon2D(x, y, ringB)) return true;
  for (const [x, y] of ringB) if (pointInPolygon2D(x, y, ringA)) return true;
  const orient = (a, b, c) => (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
  const segInter = (p1, p2, p3, p4) => {
    const d1 = orient(p3, p4, p1);
    const d2 = orient(p3, p4, p2);
    const d3 = orient(p1, p2, p3);
    const d4 = orient(p1, p2, p4);
    return ((d1 > 0 && d2 < 0) || (d1 < 0 && d2 > 0)) && ((d3 > 0 && d4 < 0) || (d3 < 0 && d4 > 0));
  };
  for (let i = 0; i < ringA.length - 1; i += 1) {
    for (let j = 0; j < ringB.length - 1; j += 1) {
      if (segInter(ringA[i], ringA[i + 1], ringB[j], ringB[j + 1])) return true;
    }
  }
  return false;
}

function pointsBounds(pointLists) {
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
  for (const list of pointLists) {
    for (const [x, y] of list) {
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
  }
  if (!Number.isFinite(minX)) return null;
  return { minX, minY, maxX, maxY, width: maxX - minX, height: maxY - minY };
}

/** 按公开规范计算自动过扫描距离（v²/(2a)，向上取 0.1 mm，夹在 [1, 20] mm）。 */
export function computeSpecAutoOverscanMm(feedMmMin = 1800, accelMmS2 = 1000) {
  const v = feedMmMin / 60;
  const d = (v * v) / (2 * accelMmS2);
  return Math.max(1.0, Math.min(20.0, Math.ceil(d * 10) / 10));
}

/**
 * 独立解析画板场景，生成物理 CNC 坐标系（+X 向右、+Y 向上，mm）下的应刻参照物。
 * 遵循 r139 白色规则与 api-contracts §3.2 排版约定（非原尺寸时四周留 16 画板单位，有填充时水平让出过扫描）。
 */
export function buildAnalyticDrawOracle(scene, {
  vectorStyle = "outline",
  widthMm,
  heightMm,
  overscanMm = 1.0,
  spotWidthMm = 0.12,
  cutIds = [],
}) {
  // 多图层任务里归“切割”层的图形：只切轮廓，不填
  const rawShapes = (scene.elements || []).flatMap((el) => {
    const shape = analyticElementPaths(el);
    return shape ? [{ ...shape, cut: cutIds.includes(el.id) }] : [];
  });

  // 1. 按 r139 判断哪些元素参与排版（被刻出的元素）
  const activeForLayout = [];
  const inkFillsBelow = [];
  let hasFills = false;

  for (const sh of rawShapes) {
    if (sh.closed) {
      if (vectorStyle === "cut") {
        if (sh.stroke !== "clear" || sh.fill !== "clear") activeForLayout.push(sh);
      } else if (vectorStyle === "outline") {
        const inked = sh.stroke === "ink" || sh.fill === "ink";
        if (sh.fill === "ink") {
          inkFillsBelow.push(sh.points);
          activeForLayout.push(sh);
        } else if (sh.fill === "white") {
          if (inked || inkFillsBelow.some((below) => ringsOverlapSimple(sh.points, below))) {
            activeForLayout.push(sh);
          }
        } else if (inked) {
          activeForLayout.push(sh);
        }
      } else {
        // fill / canvas
        const fillAll = vectorStyle === "fill";
        const fillIt = !sh.cut && (sh.fill === "ink" || (fillAll && sh.fill === "clear" && sh.stroke === "ink"));
        const strokeIt = sh.stroke === "ink" || (fillAll && sh.stroke === "clear" && sh.fill === "ink");
        if (fillIt) hasFills = true;
        if (fillIt || strokeIt) activeForLayout.push(sh);
      }
    } else if (vectorStyle === "cut") {
      if (sh.stroke !== "clear") activeForLayout.push(sh);
    } else if (sh.stroke === "ink") {
      activeForLayout.push(sh);
    }
  }

  const layoutBounds = pointsBounds(activeForLayout.map((s) => s.points));
  if (!layoutBounds) throw new Error("画板场景解析后没有可刻图形");

  // 2. 换算画板坐标到物理毫米（匹配 api-contracts §3.2：四周 16 画板单位 + 过扫描）
  const PADDING = 16;
  const reachX = hasFills ? overscanMm : 0;
  const reachY = 0;
  const frameW = layoutBounds.width + 2 * PADDING;
  const frameH = layoutBounds.height + 2 * PADDING;
  const innerW = widthMm - 2 * reachX;
  const innerH = heightMm - 2 * reachY;
  const scale = Math.min(innerW / frameW, innerH / frameH);
  const ox = (widthMm - frameW * scale) / 2;
  const oy = (heightMm - frameH * scale) / 2;

  const toPhysical = (pts) =>
    pts.map(([cx, cy]) => {
      const mx = (cx - layoutBounds.minX + PADDING) * scale + ox;
      const yDown = (cy - layoutBounds.minY + PADDING) * scale + oy;
      return [mx, heightMm - yDown];
    });

  // 3. 构建最终应刻参照物
  if (vectorStyle === "outline" || vectorStyle === "cut") {
    const polylines = activeForLayout.map((s) => toPhysical(s.points));
    const bounds = pointsBounds(polylines);
    return { kind: "outline", polylines, bounds, scale, targetWidthMm: widthMm, targetHeightMm: heightMm };
  }

  const paintOps = [];
  const whiteOcclusionRings = [];
  const engravedPoints = [];
  let paintedBelow = false;

  for (const sh of rawShapes) {
    const physPts = toPhysical(sh.points);
    if (sh.closed) {
      const fillAll = vectorStyle === "fill";
      const fillIt = !sh.cut && (sh.fill === "ink" || (fillAll && sh.fill === "clear" && sh.stroke === "ink"));
      const strokeIt = sh.stroke === "ink" || (fillAll && sh.stroke === "clear" && sh.fill === "ink");
      if (fillIt) {
        paintOps.push({ type: "fill", rings: [physPts], rule: "evenodd" });
        engravedPoints.push(physPts);
        paintedBelow = true;
      }
      if (sh.fill === "white") {
        paintOps.push({ type: "erase", rings: [physPts], rule: "evenodd" });
        if (paintedBelow) whiteOcclusionRings.push(physPts);
      }
      if (sh.stroke === "white" && sh.strokeWidth > 0) {
        paintOps.push({ type: "stroke", polylines: [physPts], widthMm: sh.strokeWidth * scale, erase: true });
      }
      if (strokeIt) {
        paintOps.push({ type: "stroke", polylines: [physPts], widthMm: spotWidthMm, erase: false });
        engravedPoints.push(physPts);
        paintedBelow = true;
      }
    } else if (sh.stroke === "ink") {
      paintOps.push({ type: "stroke", polylines: [physPts], widthMm: spotWidthMm, erase: false });
      engravedPoints.push(physPts);
      paintedBelow = true;
    } else if (sh.stroke === "white" && sh.strokeWidth > 0) {
      paintOps.push({ type: "stroke", polylines: [physPts], widthMm: sh.strokeWidth * scale, erase: true });
    }
  }

  const bounds = pointsBounds(engravedPoints);
  return {
    kind: "fill",
    paintOps,
    whiteOcclusionRings,
    // 要求描边的图形的边；填充或白色留白的边不在里面，沿它们多描会被单独报出来
    strokePolylines: paintOps.filter((op) => op.type === "stroke" && !op.erase).flatMap((op) => op.polylines),
    bounds,
    scale,
    targetWidthMm: widthMm,
    targetHeightMm: heightMm,
  };
}

/** 生成给定宽高（像素）的最小纯白 PNG Data URL，供画板矢量模式对齐宽高比（后端仅读图头）。 */
export function buildBlankPngDataUrl(width = 32, height = 32) {
  const w = Math.max(4, Math.round(width));
  const h = Math.max(4, Math.round(height));
  const rgba = new Uint8Array(w * h * 4);
  rgba.fill(255);
  return `data:image/png;base64,${encodeRgbaPng(rgba, w, h).toString("base64")}`;
}

// ---------- 2. 合成不对称图片（纯黑白 120×90，左上 F + 右上圆 + 右下带孔方块，绝无对称性） ----------

export function buildAsymmetricTestImage(width = 120, height = 90) {
  const binaryMask = new Uint8Array(width * height); // 1 = 黑(应刻), 0 = 白(不刻)
  const rgba = new Uint8Array(width * height * 4);
  const paintBlack = (x, y) => {
    if (x >= 0 && x < width && y >= 0 && y < height) binaryMask[y * width + x] = 1;
  };
  const clearWhite = (x, y) => {
    if (x >= 0 && x < width && y >= 0 && y < height) binaryMask[y * width + x] = 0;
  };

  // 1. 左上不对称粗体字母 F
  for (let y = 10; y < 78; y += 1) {
    for (let x = 10; x < 22; x += 1) paintBlack(x, y); // 竖杠
  }
  for (let y = 10; y < 22; y += 1) {
    for (let x = 10; x < 48; x += 1) paintBlack(x, y); // 顶横杠
  }
  for (let y = 38; y < 49; y += 1) {
    for (let x = 10; x < 40; x += 1) paintBlack(x, y); // 中横杠
  }

  // 2. 右上实心圆（圆心 (92, 24), 半径 13）
  for (let y = 8; y <= 40; y += 1) {
    for (let x = 76; x <= 108; x += 1) {
      if (Math.hypot(x - 92, y - 24) <= 13) paintBlack(x, y);
    }
  }

  // 3. 右下带封闭孔方块（外 [64, 112]×[48, 82]，内白孔 [76, 100]×[56, 74]）
  for (let y = 48; y < 82; y += 1) {
    for (let x = 64; x < 112; x += 1) paintBlack(x, y);
  }
  for (let y = 56; y < 74; y += 1) {
    for (let x = 76; x < 100; x += 1) clearWhite(x, y);
  }

  for (let i = 0; i < width * height; i += 1) {
    const v = binaryMask[i] ? 0 : 255;
    rgba[i * 4] = v;
    rgba[i * 4 + 1] = v;
    rgba[i * 4 + 2] = v;
    rgba[i * 4 + 3] = 255;
  }

  const pngBuffer = encodeRgbaPng(rgba, width, height);
  return {
    width,
    height,
    binaryMask, // row 0 = 顶边, 1 = 应刻黑像素
    pngBuffer,
    dataUrl: `data:image/png;base64,${pngBuffer.toString("base64")}`,
  };
}

// ---------- 3. 跨平台系统字体查找 + SFNT 字形校验 + TTC 单面提取器 ----------

function readTableDirectory(buf, sfntOffset) {
  if (sfntOffset + 12 > buf.length) return null;
  const numTables = buf.readUInt16BE(sfntOffset + 4);
  if (sfntOffset + 12 + numTables * 16 > buf.length) return null;
  const tables = new Map();
  for (let i = 0; i < numTables; i += 1) {
    const recOff = sfntOffset + 12 + i * 16;
    const tag = buf.subarray(recOff, recOff + 4).toString("ascii");
    const checkSum = buf.readUInt32BE(recOff + 4);
    const offset = buf.readUInt32BE(recOff + 8);
    const length = buf.readUInt32BE(recOff + 12);
    tables.set(tag, { tag, checkSum, offset, length });
  }
  return { sfntOffset, numTables, tables };
}

function readFaceFamilyNames(buf, tables) {
  const nameTbl = tables.get("name");
  if (!nameTbl || nameTbl.offset + 6 > buf.length) return [];
  const base = nameTbl.offset;
  const count = buf.readUInt16BE(base + 2);
  const strOffset = base + buf.readUInt16BE(base + 4);
  const names = [];
  for (let i = 0; i < count; i += 1) {
    const r = base + 6 + i * 12;
    if (r + 12 > buf.length) break;
    const platformId = buf.readUInt16BE(r);
    const nameId = buf.readUInt16BE(r + 6);
    if (nameId !== 1) continue; // Family name
    const len = buf.readUInt16BE(r + 8);
    const off = strOffset + buf.readUInt16BE(r + 10);
    if (off + len > buf.length) continue;
    const slice = buf.subarray(off, off + len);
    if (platformId === 3 || platformId === 0) {
      // UTF-16BE
      let s = "";
      for (let k = 0; k + 1 < slice.length; k += 2) {
        s += String.fromCharCode((slice[k] << 8) | slice[k + 1]);
      }
      names.push(s);
    } else if (platformId === 1) {
      names.push(slice.toString("latin1"));
    }
  }
  return names;
}

function cmapHasCodePoint(buf, tables, cp) {
  const cmap = tables.get("cmap");
  if (!cmap || cmap.offset + 4 > buf.length) return false;
  const base = cmap.offset;
  const numSubtables = buf.readUInt16BE(base + 2);
  for (let i = 0; i < numSubtables; i += 1) {
    const rec = base + 4 + i * 8;
    if (rec + 8 > buf.length) break;
    const subOff = base + buf.readUInt32BE(rec + 4);
    if (subOff + 4 > buf.length) continue;
    const format = buf.readUInt16BE(subOff);
    if (format === 4 && cp <= 0xffff) {
      const segCount = buf.readUInt16BE(subOff + 6) / 2;
      const endCodes = subOff + 14;
      const startCodes = endCodes + segCount * 2 + 2;
      const idDeltas = startCodes + segCount * 2;
      const idRangeOffsets = idDeltas + segCount * 2;
      for (let s = 0; s < segCount; s += 1) {
        const end = buf.readUInt16BE(endCodes + s * 2);
        const start = buf.readUInt16BE(startCodes + s * 2);
        if (cp < start || cp > end) continue;
        const rangeOff = buf.readUInt16BE(idRangeOffsets + s * 2);
        let gid;
        if (rangeOff === 0) {
          gid = (cp + buf.readInt16BE(idDeltas + s * 2)) & 0xffff;
        } else {
          const addr = idRangeOffsets + s * 2 + rangeOff + (cp - start) * 2;
          if (addr + 2 > buf.length) return false;
          gid = buf.readUInt16BE(addr);
        }
        if (gid !== 0) return true;
      }
    } else if (format === 12) {
      const nGroups = buf.readUInt32BE(subOff + 12);
      for (let g = 0; g < nGroups; g += 1) {
        const gOff = subOff + 16 + g * 12;
        if (gOff + 12 > buf.length) break;
        const start = buf.readUInt32BE(gOff);
        const end = buf.readUInt32BE(gOff + 4);
        const startGid = buf.readUInt32BE(gOff + 8);
        if (cp >= start && cp <= end) {
          if (startGid + (cp - start) > 0) return true;
        }
      }
    }
  }
  return false;
}

/**
 * 解析 TTF/OTF/TTC 字体文件，按与 MOSS 一致的规则挑选 faceIndex（优先含 "CJK SC" 的子面，否则 0），
 * 并在为 TTC 合集时提取该子面为独立可被浏览器 FontFace 加载的 SFNT Buffer。
 */
export function extractStandaloneSfntFace(fontBuffer, requiredText = "") {
  if (!Buffer.isBuffer(fontBuffer) || fontBuffer.length < 16) return null;
  const tag = fontBuffer.subarray(0, 4).toString("ascii");
  let sfntOffsets = [];
  let isTtc = false;

  if (tag === "ttcf") {
    isTtc = true;
    const numFonts = fontBuffer.readUInt32BE(8);
    if (numFonts === 0 || 12 + numFonts * 4 > fontBuffer.length) return null;
    for (let i = 0; i < numFonts; i += 1) {
      sfntOffsets.push(fontBuffer.readUInt32BE(12 + i * 4));
    }
  } else if (
    tag === "OTTO" || tag === "true"
    || (fontBuffer[0] === 0 && fontBuffer[1] === 1 && fontBuffer[2] === 0 && fontBuffer[3] === 0)
  ) {
    sfntOffsets = [0];
  } else {
    return null;
  }

  let selectedIndex = 0;
  for (let i = 0; i < sfntOffsets.length; i += 1) {
    const dir = readTableDirectory(fontBuffer, sfntOffsets[i]);
    if (!dir) continue;
    const names = readFaceFamilyNames(fontBuffer, dir.tables);
    if (names.some((n) => n.includes("CJK SC"))) {
      selectedIndex = i;
      break;
    }
  }

  const chosenOffset = sfntOffsets[selectedIndex];
  const dir = readTableDirectory(fontBuffer, chosenOffset);
  if (!dir) return null;

  for (const ch of requiredText) {
    if (ch === "\n" || ch === "\r" || ch === " ") continue;
    if (!cmapHasCodePoint(fontBuffer, dir.tables, ch.codePointAt(0))) {
      return null;
    }
  }

  if (!isTtc) {
    return { faceIndex: 0, sfntBuffer: fontBuffer, isTtc: false };
  }

  // 重建独立单面 SFNT：12 字节头 + 16*N 表目录 + 各 4 字节对齐的表体
  const entries = [...dir.tables.values()].sort((a, b) => a.tag.localeCompare(b.tag));
  const headerSize = 12 + entries.length * 16;
  let totalSize = headerSize;
  const paddedLengths = entries.map((e) => (e.length + 3) & ~3);
  for (const pl of paddedLengths) totalSize += pl;

  const out = Buffer.alloc(totalSize);
  // 复制原 sfnt 12 字节头（scalerType, numTables, searchRange, entrySelector, rangeShift）
  fontBuffer.copy(out, 0, chosenOffset, chosenOffset + 12);
  let dataCursor = headerSize;
  for (let i = 0; i < entries.length; i += 1) {
    const e = entries[i];
    const rec = 12 + i * 16;
    out.write(e.tag, rec, 4, "ascii");
    out.writeUInt32BE(e.checkSum, rec + 4);
    out.writeUInt32BE(dataCursor, rec + 8);
    out.writeUInt32BE(e.length, rec + 12);
    fontBuffer.copy(out, dataCursor, e.offset, e.offset + e.length);
    dataCursor += paddedLengths[i];
  }
  return { faceIndex: selectedIndex, sfntBuffer: out, isTtc: true };
}

function listSystemFontCandidates(platform = process.platform) {
  if (platform === "darwin") {
    const list = [
      "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
      "/Library/Fonts/Arial Unicode.ttf",
      "/System/Library/Fonts/Supplemental/STSong.ttf",
      "/System/Library/Fonts/PingFang.ttc",
      "/System/Library/Fonts/Hiragino Sans GB.ttc",
      "/System/Library/Fonts/STHeiti Medium.ttc",
      "/System/Library/Fonts/Supplemental/Songti.ttc",
    ];
    for (const bucket of ["com_apple_MobileAsset_Font8", "com_apple_MobileAsset_Font7", "com_apple_MobileAsset_Font6"]) {
      const dir = join("/System/Library/AssetsV2", bucket);
      if (!existsSync(dir)) continue;
      try {
        for (const name of readdirSync(dir).sort()) {
          if (!name.endsWith(".asset")) continue;
          const pf = join(dir, name, "AssetData", "PingFang.ttc");
          if (existsSync(pf)) list.push(pf);
        }
      } catch { /* ignore */ }
    }
    return list;
  }
  if (platform === "win32") {
    const root = process.env.SystemRoot || process.env.WINDIR || "C:\\Windows";
    const fontsDir = join(root, "Fonts");
    return [
      join(fontsDir, "simhei.ttf"),
      join(fontsDir, "deng.ttf"),
      join(fontsDir, "simkai.ttf"),
      join(fontsDir, "msyh.ttc"),
      join(fontsDir, "msyhbd.ttc"),
      join(fontsDir, "simsun.ttc"),
    ];
  }
  return [
    "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttf",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
  ];
}

/** 跨平台查找支持目标字符串（含汉字与英文）的真实系统字体，并返回其独立 SFNT Buffer。 */
export function findFontForGeometryTest(requiredText = "回R", platform = process.platform) {
  for (const fontPath of listSystemFontCandidates(platform)) {
    if (!existsSync(fontPath)) continue;
    try {
      const raw = readFileSync(fontPath);
      const extracted = extractStandaloneSfntFace(raw, requiredText);
      if (extracted) {
        return { fontPath, ...extracted };
      }
    } catch { /* 尝试下一个字体 */ }
  }
  return null;
}

// ---------- 4. 内置 22 个几何比对用例（全自绘，零外部版权素材） ----------

function baseEl(overrides) {
  return {
    angle: 0,
    strokeColor: "#000000",
    backgroundColor: "transparent",
    fillStyle: "solid",
    strokeWidth: 2,
    roughness: 0,
    opacity: 100,
    isDeleted: false,
    ...overrides,
  };
}

export const BUILTIN_GEOMETRY_CASES = Object.freeze([
  // --- A. 画板基本图形（10 用例） ---
  {
    id: "draw_rect_outline",
    category: "draw",
    title: "画板：矩形轮廓",
    vectorStyle: "outline",
    widthMm: 30,
    heightMm: 22,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "r1", type: "rectangle", x: 0, y: 0, width: 120, height: 80 }),
      ],
    },
  },
  {
    id: "draw_circle_outline",
    category: "draw",
    title: "画板：圆形轮廓",
    vectorStyle: "outline",
    widthMm: 26,
    heightMm: 26,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "c1", type: "ellipse", x: 0, y: 0, width: 100, height: 100 }),
      ],
    },
  },
  {
    id: "draw_rotated_rect",
    category: "draw",
    title: "画板：旋转不对称图形（35°）",
    vectorStyle: "outline",
    widthMm: 34,
    heightMm: 30,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "rot1", type: "rectangle", x: 0, y: 0, width: 120, height: 48, angle: (35 * Math.PI) / 180 }),
        baseEl({ id: "dot1", type: "ellipse", x: 105, y: 5, width: 18, height: 18 }),
      ],
    },
  },
  {
    id: "draw_rounded_rect",
    category: "draw",
    title: "画板：圆角矩形轮廓",
    vectorStyle: "outline",
    widthMm: 32,
    heightMm: 22,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "rr1", type: "rectangle", x: 0, y: 0, width: 120, height: 80, roundness: { type: 3, value: 24 } }),
      ],
    },
  },
  {
    id: "draw_holed_fill",
    category: "draw",
    title: "画板：带孔图形填充（深底+白色内圆孔）",
    vectorStyle: "fill",
    widthMm: 32,
    heightMm: 28,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "outer", type: "rectangle", x: 0, y: 0, width: 120, height: 100, backgroundColor: "#111111" }),
        baseEl({ id: "hole", type: "ellipse", x: 35, y: 25, width: 50, height: 50, strokeColor: "transparent", backgroundColor: "#ffffff" }),
      ],
    },
  },
  {
    id: "draw_overlap_fill",
    category: "draw",
    title: "画板：重叠填充（合并只刻一遍、无重复刻）",
    vectorStyle: "fill",
    widthMm: 34,
    heightMm: 28,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "a", type: "rectangle", x: 0, y: 0, width: 90, height: 70, backgroundColor: "#111111" }),
        baseEl({ id: "b", type: "rectangle", x: 45, y: 30, width: 90, height: 70, backgroundColor: "#111111" }),
      ],
    },
  },
  {
    id: "draw_overlap_white_gap",
    category: "draw",
    title: "画板：重叠填充上压白块（留白四周不多描一圈）",
    vectorStyle: "fill",
    widthMm: 34,
    heightMm: 28,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "a", type: "rectangle", x: 0, y: 0, width: 90, height: 70, backgroundColor: "#111111" }),
        baseEl({ id: "b", type: "rectangle", x: 45, y: 30, width: 90, height: 70, backgroundColor: "#111111" }),
        baseEl({ id: "gap", type: "rectangle", x: 52, y: 38, width: 28, height: 20, strokeColor: "transparent", backgroundColor: "#ffffff" }),
      ],
    },
  },
  {
    id: "draw_overlap_unstroked_canvas",
    category: "draw",
    title: "画板：没描边的底板压着有描边的方块（底板外框不描）",
    vectorStyle: "canvas",
    widthMm: 34,
    heightMm: 28,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "plate", type: "rectangle", x: 0, y: 0, width: 100, height: 80, strokeColor: "transparent", backgroundColor: "#111111" }),
        baseEl({ id: "tab", type: "rectangle", x: 70, y: 20, width: 60, height: 36, backgroundColor: "#111111" }),
      ],
    },
  },
  {
    id: "draw_layers_engrave_cut",
    category: "draw",
    title: "画板多图层：重叠填充压白块先雕，外框后切",
    vectorStyle: "fill",
    widthMm: 80,
    heightMm: 64,
    cutIds: ["frame"],
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "frame", type: "rectangle", x: -20, y: -15, width: 175, height: 130 }),
        baseEl({ id: "a", type: "rectangle", x: 0, y: 0, width: 90, height: 70, backgroundColor: "#111111" }),
        baseEl({ id: "b", type: "rectangle", x: 45, y: 30, width: 90, height: 70, backgroundColor: "#111111" }),
        baseEl({ id: "gap", type: "rectangle", x: 52, y: 38, width: 28, height: 20, strokeColor: "transparent", backgroundColor: "#ffffff" }),
      ],
    },
  },
  {
    id: "draw_white_occlusion_fill",
    category: "draw",
    title: "画板：白色遮挡（r139 填充挡底、断线、顶层复刻）",
    vectorStyle: "fill",
    widthMm: 36,
    heightMm: 32,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "bg", type: "rectangle", x: 0, y: 0, width: 120, height: 90, backgroundColor: "#111111" }),
        baseEl({ id: "ln", type: "line", x: 0, y: 105, width: 120, height: 0, points: [[0, 0], [120, 0]] }),
        baseEl({ id: "wh", type: "rectangle", x: 42, y: 18, width: 36, height: 98, strokeColor: "transparent", backgroundColor: "#ffffff" }),
        baseEl({ id: "top", type: "rectangle", x: 52, y: 36, width: 16, height: 16, backgroundColor: "#111111" }),
      ],
    },
  },
  {
    id: "draw_white_outline_r139",
    category: "draw",
    title: "画板：白色规则（r139 轮廓：压深底描边、单独白框不刻）",
    vectorStyle: "outline",
    widthMm: 36,
    heightMm: 24,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "dark", type: "rectangle", x: 0, y: 0, width: 100, height: 80, backgroundColor: "#111111" }),
        baseEl({ id: "w_on_dark", type: "ellipse", x: 25, y: 15, width: 50, height: 50, strokeColor: "transparent", backgroundColor: "#ffffff" }),
        baseEl({ id: "w_alone", type: "rectangle", x: 115, y: 10, width: 40, height: 40, strokeColor: "#ffffff", backgroundColor: "#ffffff" }),
        baseEl({ id: "w_line", type: "line", x: 115, y: 65, width: 40, height: 0, points: [[0, 0], [40, 0]], strokeColor: "#ffffff" }),
      ],
    },
  },
  {
    id: "draw_white_cut_r139",
    category: "draw",
    title: "画板：切割不看颜色（r139 切缝关闭、深底白孔照切）",
    vectorStyle: "cut",
    widthMm: 30,
    heightMm: 24,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "plate", type: "rectangle", x: 0, y: 0, width: 120, height: 90, backgroundColor: "#111111" }),
        baseEl({ id: "hole_w", type: "ellipse", x: 40, y: 25, width: 40, height: 40, strokeColor: "transparent", backgroundColor: "#ffffff" }),
      ],
    },
  },
  {
    id: "draw_open_lines",
    category: "draw",
    title: "画板：开放折线与斜线（不自动闭合）",
    vectorStyle: "outline",
    widthMm: 32,
    heightMm: 24,
    scene: {
      type: "excalidraw",
      version: 2,
      elements: [
        baseEl({ id: "l1", type: "line", x: 0, y: 0, width: 120, height: 80, points: [[0, 0], [120, 0], [60, 80]] }),
        baseEl({ id: "l2", type: "line", x: 10, y: 60, width: 90, height: 20, points: [[0, 20], [90, 0]] }),
      ],
    },
  },

  // --- B. SVG 矢量导入与雕刻（8 个全自绘用例） ---
  {
    id: "svg_viewbox_mm",
    category: "svg",
    title: "SVG：viewBox 与毫米单位（1:1 原尺寸轮廓）",
    vectorStyle: "outline",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" width="30mm" height="18mm" viewBox="0 0 300 180">
      <polygon fill="none" stroke="#000000" stroke-width="2" points="10,10 110,10 110,55 55,55 55,170 10,170"/>
      <circle fill="none" stroke="#000000" stroke-width="2" cx="230" cy="60" r="45"/>
      <rect fill="none" stroke="#000000" stroke-width="2" x="180" y="125" width="105" height="45"/>
    </svg>`,
  },
  {
    id: "svg_nested_transforms",
    category: "svg",
    title: "SVG：多层嵌套变换（translate + rotate + scale）",
    vectorStyle: "outline",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" width="34mm" height="24mm" viewBox="0 0 34 24">
      <g transform="translate(17 12) rotate(22) scale(1.15 0.9)">
        <g transform="translate(-10 -6)">
          <path fill="none" stroke="#000" stroke-width="0.4" d="M 0 0 L 18 0 L 22 6 L 14 12 L 0 12 L 0 4 L 8 4 L 8 8 L 3 8 Z"/>
          <circle fill="none" stroke="#000" stroke-width="0.4" cx="15" cy="6" r="2.2"/>
        </g>
      </g>
    </svg>`,
  },
  {
    id: "svg_evenodd_holes",
    category: "svg",
    title: "SVG：奇偶规则 3 层嵌套孔洞填充（evenodd）",
    vectorStyle: "fill",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" width="24mm" height="24mm" viewBox="0 0 240 240">
      <path fill="#000000" fill-rule="evenodd" d="M 0 0 H 240 V 240 H 0 Z M 45 45 H 195 V 195 H 45 Z M 92 92 H 148 V 148 H 92 Z"/>
    </svg>`,
  },
  {
    id: "svg_curves_arcs",
    category: "svg",
    title: "SVG：三次/二次贝塞尔曲线与椭圆弧（C / Q / A）",
    vectorStyle: "outline",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" width="30mm" height="22mm" viewBox="0 0 300 220">
      <path fill="none" stroke="#000" stroke-width="2"
        d="M 20 180 C 20 40 130 15 170 85 Q 215 145 265 95 A 45 35 0 0 1 205 195 A 60 40 0 0 1 20 180 Z"/>
      <circle fill="none" stroke="#000" stroke-width="2" cx="95" cy="115" r="24"/>
    </svg>`,
  },
  {
    id: "svg_use_symbol",
    category: "svg",
    title: "SVG：<use> 与 <symbol viewBox> 嵌套复用填充",
    vectorStyle: "fill",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="34mm" height="24mm" viewBox="0 0 34 24">
      <defs>
        <symbol id="flag" viewBox="0 0 100 100">
          <polygon fill="#000" points="0,0 100,0 70,50 100,100 0,100"/>
        </symbol>
        <g id="row">
          <use href="#flag" x="0" y="0" width="9" height="9"/>
          <use xlink:href="#flag" x="13" y="0" width="9" height="9"/>
        </g>
      </defs>
      <use href="#row" x="1" y="1"/>
      <use href="#row" transform="translate(6 12)"/>
    </svg>`,
  },
  {
    id: "svg_css_classes",
    category: "svg",
    title: "SVG：CSS 类样式（填充/描边/白色遮挡/隐藏元素过滤）",
    vectorStyle: "canvas",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" width="32mm" height="20mm" viewBox="0 0 32 20">
      <style>
        .solid { fill: #111111; stroke: none; }
        .cutout { fill: #ffffff; stroke: none; }
        .wire { fill: none; stroke: #cc0000; stroke-width: 0.4; }
        .off { display: none; }
        .inv { opacity: 0; }
      </style>
      <rect class="solid" x="0" y="0" width="16" height="20"/>
      <rect class="cutout" x="4" y="5" width="8" height="10"/>
      <polygon class="wire" points="20,2 32,2 26,18"/>
      <rect class="solid off" x="18" y="10" width="12" height="8"/>
      <circle class="solid inv" cx="26" cy="14" r="4"/>
    </svg>`,
  },
  {
    id: "svg_mirror_transform",
    category: "svg",
    title: "SVG：显式镜像变换（scale(-1 1) 与 scale(1 -1)）",
    vectorStyle: "outline",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" width="32mm" height="20mm" viewBox="0 0 32 20">
      <g>
        <path fill="none" stroke="#000" stroke-width="0.4" d="M 1 2 H 11 V 6 H 5 V 9 H 9 V 13 H 5 V 18 H 1 Z"/>
      </g>
      <g transform="translate(26 0) scale(-1 1)">
        <path fill="none" stroke="#000" stroke-width="0.4" d="M 1 2 H 11 V 6 H 5 V 9 H 9 V 13 H 5 V 18 H 1 Z"/>
      </g>
      <g transform="translate(27 20) scale(1 -1)">
        <polygon fill="none" stroke="#000" stroke-width="0.4" points="0,2 4,2 4,14 2,14 2,5 0,5"/>
      </g>
    </svg>`,
  },
  {
    id: "svg_cut_holes",
    category: "svg",
    title: "SVG：零件外框 + 异色孔洞切割（切缝关闭、r139 不看颜色）",
    vectorStyle: "cut",
    svg: `<svg xmlns="http://www.w3.org/2000/svg" width="30mm" height="20mm" viewBox="0 0 30 20">
      <rect fill="#000000" x="0" y="0" width="30" height="20" rx="3" ry="3"/>
      <circle fill="#ffffff" cx="9" cy="10" r="4"/>
      <rect fill="#222222" x="18" y="6" width="7" height="8"/>
    </svg>`,
  },

  // --- C. 文字（2 用例：含封闭孔汉字 + 不对称英文） ---
  {
    id: "text_cjk_latin_outline",
    category: "text",
    title: "文字：汉字封闭孔+英文（回R，轮廓，左下原点）",
    text: "回R",
    textFill: "outline",
    fontSizeMm: 14,
    letterSpacingMm: 0,
    origin: "lower_left",
  },
  {
    id: "text_cjk_latin_fill",
    category: "text",
    title: "文字：汉字封闭孔+英文（回R，实心填充保孔，中心原点）",
    text: "回R",
    textFill: "fill",
    fontSizeMm: 14,
    letterSpacingMm: 0,
    origin: "center",
  },

  // --- D. 图片（2 用例：不对称图案防镜像） ---
  {
    id: "image_asymmetric_threshold",
    category: "image",
    title: "图片：不对称图案阈值光栅（左上F+右上圆+右下带孔块）",
    engravingMode: "raster",
    imageMode: "threshold",
    threshold: 128,
    widthMm: 24,
  },
  {
    id: "image_asymmetric_outline",
    category: "image",
    title: "图片：不对称图案轮廓描边",
    engravingMode: "outline",
    widthMm: 24,
  },
]);

export function getBuiltinCaseIds() {
  return BUILTIN_GEOMETRY_CASES.map((c) => c.id);
}
