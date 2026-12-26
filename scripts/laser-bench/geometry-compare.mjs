// 激光雕刻图形几何比对与差异图生成引擎（纯 Node，零第三方依赖）：
// - 物理坐标系统一为 CNC 右手系（+X 向右、+Y 向上，单位 mm，原点在任务起始激光头处）；
// - 支持轮廓类（双向最大距离/Hausdorff）与填充/光栅类（光斑宽度展开、漏刻/多刻面积、孔洞与白色遮挡留白）；
// - 支持尺寸、位置、D4 对称性（镜像/上下颠倒/旋转）、漏图形/多图形（连通域匹配）与重复刻（共线重迭长度）检测；
// - 产出零依赖三联 RGBA PNG 差异图（左：应刻参考 ｜ 中：实刻刀路 ｜ 右：绿命中/蓝漏刻/红多刻/橙重复分色图）。

import { deflateSync } from "node:zlib";

// ---------- 1. 精确 2D 欧氏距离变换（Felzenszwalb & Huttenlocher 2012, O(W·H)） ----------

const EDT_INF = 1e20;

function edt1d(f, n, out, v, z) {
  let k = 0;
  v[0] = 0;
  z[0] = -EDT_INF;
  z[1] = EDT_INF;
  for (let q = 1; q < n; q += 1) {
    let s;
    while (true) {
      const r = v[k];
      s = ((f[q] + q * q) - (f[r] + r * r)) / (2 * q - 2 * r);
      if (s <= z[k]) {
        k -= 1;
      } else {
        break;
      }
    }
    k += 1;
    v[k] = q;
    z[k] = s;
    z[k + 1] = EDT_INF;
  }
  k = 0;
  for (let q = 0; q < n; q += 1) {
    while (z[k + 1] < q) k += 1;
    const d = q - v[k];
    out[q] = d * d + f[v[k]];
  }
}

/** 计算二值掩码（非 0 为前景）中每个像素到最近前景像素的精确欧氏距离（单位：像素）。无前景时全为 Infinity。 */
export function exactEuclideanDistanceTransform(mask, width, height) {
  const total = width * height;
  const dist = new Float32Array(total);
  let hasFg = false;
  for (let i = 0; i < total; i += 1) {
    if (mask[i]) {
      dist[i] = 0;
      hasFg = true;
    } else {
      dist[i] = EDT_INF;
    }
  }
  if (!hasFg) {
    dist.fill(Infinity);
    return dist;
  }

  const maxDim = Math.max(width, height);
  const f = new Float64Array(maxDim);
  const d = new Float64Array(maxDim);
  const v = new Int32Array(maxDim);
  const z = new Float64Array(maxDim + 1);

  // 列向 1D EDT
  for (let x = 0; x < width; x += 1) {
    for (let y = 0; y < height; y += 1) f[y] = dist[y * width + x];
    edt1d(f, height, d, v, z);
    for (let y = 0; y < height; y += 1) dist[y * width + x] = d[y];
  }
  // 行向 1D EDT
  for (let y = 0; y < height; y += 1) {
    const rowOff = y * width;
    for (let x = 0; x < width; x += 1) f[x] = dist[rowOff + x];
    edt1d(f, width, d, v, z);
    for (let x = 0; x < width; x += 1) dist[rowOff + x] = Math.sqrt(d[x]);
  }
  return dist;
}

// ---------- 2. 物理坐标网格与光栅化辅助 ----------

export function createPhysicalGrid(bounds, { pxPerMm = 20, marginMm = 1.5, maxGridSide = 1400 } = {}) {
  const minX = bounds.minX - marginMm;
  const minY = bounds.minY - marginMm;
  const maxX = bounds.maxX + marginMm;
  const maxY = bounds.maxY + marginMm;
  const spanX = Math.max(maxX - minX, 0.5);
  const spanY = Math.max(maxY - minY, 0.5);
  const maxSpan = Math.max(spanX, spanY);
  const effectivePxPerMm = Math.max(4, Math.min(pxPerMm, maxGridSide / maxSpan));
  const width = Math.max(8, Math.ceil(spanX * effectivePxPerMm));
  const height = Math.max(8, Math.ceil(spanY * effectivePxPerMm));
  const pixelMm = 1 / effectivePxPerMm;
  return {
    minX,
    minY,
    maxX: minX + width * pixelMm,
    maxY: minY + height * pixelMm,
    width,
    height,
    pxPerMm: effectivePxPerMm,
    pixelMm,
  };
}

/** 物理坐标 (xMm, yMm)（+Y 向上）映射到栅格像素中心坐标 (col, row)（row=0 为顶部 maxY）。 */
export function mmToGrid(grid, xMm, yMm) {
  const col = (xMm - grid.minX) * grid.pxPerMm - 0.5;
  const row = (grid.maxY - yMm) * grid.pxPerMm - 0.5;
  return [col, row];
}

export function gridToMm(grid, col, row) {
  const xMm = grid.minX + (col + 0.5) * grid.pixelMm;
  const yMm = grid.maxY - (row + 0.5) * grid.pixelMm;
  return [xMm, yMm];
}

/** 将线段数组光栅化到 1px 中心线二值掩码（步长 0.35 px，避免漏像素）。 */
export function rasterizeSegmentsToMask(segments, grid) {
  const { width, height, pxPerMm } = grid;
  const mask = new Uint8Array(width * height);
  let clippedCount = 0;

  for (const seg of segments) {
    const [c1, r1] = mmToGrid(grid, seg.x1, seg.y1);
    const [c2, r2] = mmToGrid(grid, seg.x2, seg.y2);
    const distPx = Math.hypot(c2 - c1, r2 - r1);
    const steps = Math.max(1, Math.ceil(distPx / 0.35));
    for (let i = 0; i <= steps; i += 1) {
      const t = i / steps;
      const col = Math.round(c1 + (c2 - c1) * t);
      const row = Math.round(r1 + (r2 - r1) * t);
      if (col >= 0 && col < width && row >= 0 && row < height) {
        mask[row * width + col] = 1;
      } else {
        clippedCount += 1;
      }
    }
  }
  return { mask, clippedCount, pxPerMm };
}

/** 将折线列表光栅化到 1px 中心线二值掩码。 */
export function rasterizePolylinesToMask(polylines, grid) {
  const segs = [];
  for (const poly of polylines) {
    for (let i = 0; i < poly.length - 1; i += 1) {
      segs.push({ x1: poly[i][0], y1: poly[i][1], x2: poly[i + 1][0], y2: poly[i + 1][1] });
    }
  }
  return rasterizeSegmentsToMask(segs, grid).mask;
}

/**
 * 扫描线多边形填充（支持 EvenOdd 与 NonZero 规则），直接写入或擦除目标掩码（paintValue = 1 或 0）。
 * rings: 物理坐标（+Y 向上，mm）的闭合环数组 [[ [x,y], ... ], ...]
 */
export function fillPolygonsOnGrid(rings, grid, targetMask, { rule = "evenodd", paintValue = 1 } = {}) {
  const { width, height } = grid;
  const edges = [];
  for (const rawRing of rings) {
    if (!Array.isArray(rawRing) || rawRing.length < 3) continue;
    const n = rawRing.length;
    for (let i = 0; i < n; i += 1) {
      const p1 = rawRing[i];
      const p2 = rawRing[(i + 1) % n];
      const [x1, y1] = mmToGrid(grid, p1[0], p1[1]);
      const [x2, y2] = mmToGrid(grid, p2[0], p2[1]);
      if (Math.abs(y1 - y2) < 1e-9) continue;
      const dir = y2 > y1 ? 1 : -1;
      const yMin = Math.min(y1, y2);
      const yMax = Math.max(y1, y2);
      edges.push({ x1, y1, x2, y2, yMin, yMax, dir, invSlope: (x2 - x1) / (y2 - y1) });
    }
  }
  if (edges.length === 0) return;

  const hits = [];
  for (let row = 0; row < height; row += 1) {
    const y = row; // 像素中心
    hits.length = 0;
    for (let e = 0; e < edges.length; e += 1) {
      const ed = edges[e];
      if (y >= ed.yMin && y < ed.yMax) {
        const x = ed.x1 + (y - ed.y1) * ed.invSlope;
        hits.push({ x, dir: ed.dir });
      }
    }
    if (hits.length < 2) continue;
    hits.sort((a, b) => a.x - b.x);
    const rowOff = row * width;

    if (rule === "nonzero") {
      let winding = 0;
      for (let i = 0; i < hits.length - 1; i += 1) {
        winding += hits[i].dir;
        if (winding !== 0) {
          const cStart = Math.max(0, Math.ceil(hits[i].x));
          const cEnd = Math.min(width - 1, Math.floor(hits[i + 1].x));
          for (let c = cStart; c <= cEnd; c += 1) targetMask[rowOff + c] = paintValue;
        }
      }
    } else {
      for (let i = 0; i + 1 < hits.length; i += 2) {
        const cStart = Math.max(0, Math.ceil(hits[i].x));
        const cEnd = Math.min(width - 1, Math.floor(hits[i + 1].x));
        for (let c = cStart; c <= cEnd; c += 1) targetMask[rowOff + c] = paintValue;
      }
    }
  }
}

/** 将源物理掩码（具有自身 sourceBounds 和 sourceW×sourceH，row=0 对应 sourceBounds.maxY）重采样到目标物理网格。 */
export function projectSourceMaskToGrid(sourceMask, sourceW, sourceH, sourceBounds, targetGrid) {
  const out = new Uint8Array(targetGrid.width * targetGrid.height);
  const srcWmm = sourceBounds.maxX - sourceBounds.minX;
  const srcHmm = sourceBounds.maxY - sourceBounds.minY;
  if (!(srcWmm > 0 && srcHmm > 0)) return out;

  for (let row = 0; row < targetGrid.height; row += 1) {
    const yMm = targetGrid.maxY - (row + 0.5) * targetGrid.pixelMm;
    if (yMm < sourceBounds.minY || yMm > sourceBounds.maxY) continue;
    const sr = Math.min(sourceH - 1, Math.max(0, Math.floor(((sourceBounds.maxY - yMm) / srcHmm) * sourceH)));
    const sRowOff = sr * sourceW;
    const tRowOff = row * targetGrid.width;
    for (let col = 0; col < targetGrid.width; col += 1) {
      const xMm = targetGrid.minX + (col + 0.5) * targetGrid.pixelMm;
      if (xMm < sourceBounds.minX || xMm > sourceBounds.maxX) continue;
      const sc = Math.min(sourceW - 1, Math.max(0, Math.floor(((xMm - sourceBounds.minX) / srcWmm) * sourceW)));
      if (sourceMask[sRowOff + sc]) out[tRowOff + col] = 1;
    }
  }
  return out;
}

/** 提取二值掩码的 1px 形态学外边界（前景且至少一个 4-邻域为背景）。 */
export function extractMaskBoundary(mask, width, height) {
  const out = new Uint8Array(width * height);
  for (let r = 0; r < height; r += 1) {
    const off = r * width;
    for (let c = 0; c < width; c += 1) {
      const idx = off + c;
      if (!mask[idx]) continue;
      if (
        c === 0 || c === width - 1 || r === 0 || r === height - 1
        || !mask[idx - 1] || !mask[idx + 1] || !mask[idx - width] || !mask[idx + width]
      ) {
        out[idx] = 1;
      }
    }
  }
  return out;
}

/** 掩码膨胀（按像素半径，借助精确 EDT）。 */
export function dilateMaskByMm(mask, grid, radiusMm) {
  if (radiusMm <= 0) return new Uint8Array(mask);
  const distPx = exactEuclideanDistanceTransform(mask, grid.width, grid.height);
  const maxPx = radiusMm * grid.pxPerMm;
  const out = new Uint8Array(mask.length);
  for (let i = 0; i < mask.length; i += 1) {
    if (distPx[i] <= maxPx) out[i] = 1;
  }
  return out;
}

/** 掩码边界与质心统计（物理坐标 mm）。 */
export function computeMaskBoundsAndCentroid(mask, grid) {
  const { width, height, minX, maxY, pixelMm } = grid;
  let minC = Infinity;
  let maxC = -Infinity;
  let minR = Infinity;
  let maxR = -Infinity;
  let sumX = 0;
  let sumY = 0;
  let count = 0;
  for (let r = 0; r < height; r += 1) {
    const off = r * width;
    const yMm = maxY - (r + 0.5) * pixelMm;
    for (let c = 0; c < width; c += 1) {
      if (!mask[off + c]) continue;
      if (c < minC) minC = c;
      if (c > maxC) maxC = c;
      if (r < minR) minR = r;
      if (r > maxR) maxR = r;
      sumX += minX + (c + 0.5) * pixelMm;
      sumY += yMm;
      count += 1;
    }
  }
  if (count === 0) return { count: 0, bounds: null, centroid: null };
  const bMinX = minX + minC * pixelMm;
  const bMaxX = minX + (maxC + 1) * pixelMm;
  const bMaxY = maxY - minR * pixelMm;
  const bMinY = maxY - (maxR + 1) * pixelMm;
  return {
    count,
    bounds: { minX: bMinX, minY: bMinY, maxX: bMaxX, maxY: bMaxY, width: bMaxX - bMinX, height: bMaxY - bMinY },
    centroid: { x: sumX / count, y: sumY / count },
  };
}

// ---------- 3. 连通域与内部孔洞检测 ----------

function extractConnectedComponents(mask, width, height, { eightConnected = true, minPixels = 1 } = {}) {
  const total = width * height;
  const visited = new Uint8Array(total);
  const queue = new Int32Array(total);
  const comps = [];
  const dirs = eightConnected
    ? [[-1, 0], [1, 0], [0, -1], [0, 1], [-1, -1], [1, -1], [-1, 1], [1, 1]]
    : [[-1, 0], [1, 0], [0, -1], [0, 1]];

  for (let i = 0; i < total; i += 1) {
    if (!mask[i] || visited[i]) continue;
    let head = 0;
    let tail = 0;
    queue[tail++] = i;
    visited[i] = 1;
    const pixels = [];
    let touchesBorder = false;
    while (head < tail) {
      const cur = queue[head++];
      pixels.push(cur);
      const r = Math.floor(cur / width);
      const c = cur - r * width;
      if (c === 0 || c === width - 1 || r === 0 || r === height - 1) touchesBorder = true;
      for (const [dc, dr] of dirs) {
        const nc = c + dc;
        const nr = r + dr;
        if (nc < 0 || nc >= width || nr < 0 || nr >= height) continue;
        const ni = nr * width + nc;
        if (mask[ni] && !visited[ni]) {
          visited[ni] = 1;
          queue[tail++] = ni;
        }
      }
    }
    if (pixels.length >= minPixels) {
      comps.push({ pixels, count: pixels.length, touchesBorder });
    }
  }
  return comps;
}

/** 查找二值填充掩码内所有封闭孔洞（不触及画布外边界的 4-连通背景区域）。 */
export function findEnclosedHoles(fillMask, grid, minHoleAreaMm2 = 0.20) {
  const { width, height, pixelMm } = grid;
  const bg = new Uint8Array(fillMask.length);
  for (let i = 0; i < fillMask.length; i += 1) bg[i] = fillMask[i] ? 0 : 1;
  const minPixels = Math.max(4, Math.round(minHoleAreaMm2 / (pixelMm * pixelMm)));
  const bgComps = extractConnectedComponents(bg, width, height, { eightConnected: false, minPixels });
  return bgComps.filter((c) => !c.touchesBorder);
}

// ---------- 4. D4 对称变换（检测左右镜像 / 上下颠倒 / 旋转 90° / 180°） ----------

const D4_TRANSFORMS = [
  { name: "identity", label: "正常方向", fn: (x, y, n) => [x, y] },
  { name: "mirror_x", label: "左右镜像", fn: (x, y, n) => [n - 1 - x, y] },
  { name: "mirror_y", label: "上下颠倒", fn: (x, y, n) => [x, n - 1 - y] },
  { name: "rot_180", label: "旋转 180°", fn: (x, y, n) => [n - 1 - x, n - 1 - y] },
  { name: "rot_90_cw", label: "顺时针旋转 90°", fn: (x, y, n) => [n - 1 - y, x] },
  { name: "rot_90_ccw", label: "逆时针旋转 90°", fn: (x, y, n) => [y, n - 1 - x] },
  { name: "mirror_diag_main", label: "主对角线镜像", fn: (x, y, n) => [y, x] },
  { name: "mirror_diag_anti", label: "副对角线镜像", fn: (x, y, n) => [n - 1 - y, n - 1 - x] },
];

function projectMaskToNormalizedSquare(mask, grid, bounds, size = 64) {
  const out = new Uint8Array(size * size);
  if (!bounds) return out;
  const side = Math.max(bounds.width, bounds.height, 1e-3);
  const cx = (bounds.minX + bounds.maxX) / 2;
  const cy = (bounds.minY + bounds.maxY) / 2;
  const half = side / 2;
  const step = side / size;
  // 把前景像素投影到归一化的 64×64 正方形（带 1px 膨胀，保证细轮廓在低分辨率下不断裂）
  for (let r = 0; r < grid.height; r += 1) {
    const off = r * grid.width;
    const yMm = grid.maxY - (r + 0.5) * grid.pixelMm;
    const nr = Math.floor(((cy + half - yMm) / side) * size);
    if (nr < 0 || nr >= size) continue;
    for (let c = 0; c < grid.width; c += 1) {
      if (!mask[off + c]) continue;
      const xMm = grid.minX + (c + 0.5) * grid.pixelMm;
      const nc = Math.floor(((xMm - (cx - half)) / side) * size);
      if (nc < 0 || nc >= size) continue;
      for (let dr = -1; dr <= 1; dr += 1) {
        const rr = nr + dr;
        if (rr < 0 || rr >= size) continue;
        for (let dc = -1; dc <= 1; dc += 1) {
          const cc = nc + dc;
          if (cc >= 0 && cc < size) out[rr * size + cc] = 1;
        }
      }
    }
  }
  void step;
  return out;
}

export function detectOrientationMismatch(expectedMask, actualMask, grid, expectedBounds, actualBounds) {
  const N = 64;
  const expSq = projectMaskToNormalizedSquare(expectedMask, grid, expectedBounds, N);
  const actSq = projectMaskToNormalizedSquare(actualMask, grid, actualBounds, N);

  const scores = {};
  for (const tr of D4_TRANSFORMS) {
    let inter = 0;
    let union = 0;
    for (let y = 0; y < N; y += 1) {
      for (let x = 0; x < N; x += 1) {
        const [tx, ty] = tr.fn(x, y, N);
        const e = expSq[ty * N + tx];
        const a = actSq[y * N + x];
        if (e && a) inter += 1;
        if (e || a) union += 1;
      }
    }
    scores[tr.name] = union > 0 ? inter / union : 0;
  }

  const idScore = scores.identity;
  let bestAlt = null;
  for (const tr of D4_TRANSFORMS) {
    if (tr.name === "identity") continue;
    if (!bestAlt || scores[tr.name] > scores[bestAlt.name]) {
      bestAlt = tr;
    }
  }
  const suspicious = Boolean(bestAlt && scores[bestAlt.name] > idScore + 0.08 && scores[bestAlt.name] >= 0.65);
  return {
    identityScore: Number(idScore.toFixed(4)),
    bestAlternative: bestAlt ? bestAlt.name : null,
    bestAlternativeLabel: bestAlt ? bestAlt.label : null,
    bestAlternativeScore: bestAlt ? Number(scores[bestAlt.name].toFixed(4)) : 0,
    suspectedTransform: suspicious ? bestAlt.name : null,
    suspectedLabel: suspicious ? bestAlt.label : null,
    scores,
  };
}

// ---------- 5. 重复刻检测（空间网格哈希 + 精确共线重迭长度） ----------

/**
 * 检测 G-code 出光段中是否存在共线重迭（重复刻同一条边或同一片填充区域）。
 * 判据：方向夹角 <= 5°（sin <= 0.087）、线间垂直距离 <= perpTolMm（默认 0.03 mm）、投影重迭 > minOverlapMm（默认 0.05 mm）。
 */
export function detectDuplicateBurns(segments, {
  perpTolMm = 0.03,
  minOverlapMm = 0.05,
  sinAngleTol = 0.087,
  cellSizeMm = 1.0,
} = {}) {
  const n = segments.length;
  if (n < 2) {
    return { duplicateLengthMm: 0, duplicateRatio: 0, duplicatePairs: 0, duplicateSegments: [] };
  }

  const pre = new Array(n);
  let totalLen = 0;
  const cells = new Map();
  const largeIndices = [];

  for (let i = 0; i < n; i += 1) {
    const s = segments[i];
    const dx = s.x2 - s.x1;
    const dy = s.y2 - s.y1;
    const len = Math.hypot(dx, dy);
    totalLen += len;
    if (len < minOverlapMm) {
      pre[i] = null;
      continue;
    }
    const ux = dx / len;
    const uy = dy / len;
    const minX = Math.min(s.x1, s.x2) - perpTolMm;
    const maxX = Math.max(s.x1, s.x2) + perpTolMm;
    const minY = Math.min(s.y1, s.y2) - perpTolMm;
    const maxY = Math.max(s.y1, s.y2) + perpTolMm;
    pre[i] = { x1: s.x1, y1: s.y1, x2: s.x2, y2: s.y2, ux, uy, len, minX, maxX, minY, maxY };

    const cx0 = Math.floor(minX / cellSizeMm);
    const cx1 = Math.floor(maxX / cellSizeMm);
    const cy0 = Math.floor(minY / cellSizeMm);
    const cy1 = Math.floor(maxY / cellSizeMm);
    const spanCells = (cx1 - cx0 + 1) * (cy1 - cy0 + 1);
    if (spanCells > 200) {
      largeIndices.push(i);
    } else {
      for (let cy = cy0; cy <= cy1; cy += 1) {
        for (let cx = cx0; cx <= cx1; cx += 1) {
          const key = `${cx},${cy}`;
          let bucket = cells.get(key);
          if (!bucket) {
            bucket = [];
            cells.set(key, bucket);
          }
          bucket.push(i);
        }
      }
    }
  }

  // 每条线段记录被更早线段覆盖的投影区间 [t0, t1]，合并后求和避免 3 重叠加多算
  const coveredIntervals = new Map();
  const duplicateSegments = [];
  let duplicatePairs = 0;
  const seenPairs = new Set();

  const testPair = (i, j) => {
    const a = pre[i];
    const b = pre[j];
    if (!a || !b) return;
    if (a.maxX < b.minX || b.maxX < a.minX || a.maxY < b.minY || b.maxY < a.minY) return;
    const cross = Math.abs(a.ux * b.uy - a.uy * b.ux);
    if (cross > sinAngleTol) return;

    // 计算 b 两端点到 a 所在直线的垂直距离
    const perp1 = Math.abs((b.x1 - a.x1) * a.uy - (b.y1 - a.y1) * a.ux);
    const perp2 = Math.abs((b.x2 - a.x1) * a.uy - (b.y2 - a.y1) * a.ux);
    if (Math.max(perp1, perp2) > perpTolMm) return;

    // 将 b 投影到 a 的参数区间 [0, a.len]
    const p1 = (b.x1 - a.x1) * a.ux + (b.y1 - a.y1) * a.uy;
    const p2 = (b.x2 - a.x1) * a.ux + (b.y2 - a.y1) * a.uy;
    const lo = Math.max(0, Math.min(p1, p2));
    const hi = Math.min(a.len, Math.max(p1, p2));
    const ov = hi - lo;
    if (ov <= minOverlapMm) return;

    duplicatePairs += 1;
    let list = coveredIntervals.get(j);
    if (!list) {
      list = [];
      coveredIntervals.set(j, list);
    }
    // 将重迭区间映射回 b 的参数坐标 [0, b.len]
    const ox1 = a.x1 + a.ux * lo;
    const oy1 = a.y1 + a.uy * lo;
    const ox2 = a.x1 + a.ux * hi;
    const oy2 = a.y1 + a.uy * hi;
    const b1 = (ox1 - b.x1) * b.ux + (oy1 - b.y1) * b.uy;
    const b2 = (ox2 - b.x1) * b.ux + (oy2 - b.y1) * b.uy;
    list.push([Math.max(0, Math.min(b1, b2)), Math.min(b.len, Math.max(b1, b2))]);
    if (duplicateSegments.length < 2000) {
      duplicateSegments.push({ x1: ox1, y1: oy1, x2: ox2, y2: oy2 });
    }
  };

  for (const bucket of cells.values()) {
    const m = bucket.length;
    if (m < 2) continue;
    for (let u = 0; u < m; u += 1) {
      const i = bucket[u];
      for (let v = u + 1; v < m; v += 1) {
        const j = bucket[v];
        const aIdx = Math.min(i, j);
        const bIdx = Math.max(i, j);
        const pk = aIdx * n + bIdx;
        if (seenPairs.has(pk)) continue;
        seenPairs.add(pk);
        testPair(aIdx, bIdx);
      }
    }
  }
  for (const li of largeIndices) {
    for (let k = 0; k < n; k += 1) {
      if (k === li) continue;
      const aIdx = Math.min(li, k);
      const bIdx = Math.max(li, k);
      const pk = aIdx * n + bIdx;
      if (seenPairs.has(pk)) continue;
      seenPairs.add(pk);
      testPair(aIdx, bIdx);
    }
  }

  let duplicateLengthMm = 0;
  for (const intervals of coveredIntervals.values()) {
    intervals.sort((a, b) => a[0] - b[0]);
    let curLo = intervals[0][0];
    let curHi = intervals[0][1];
    for (let k = 1; k < intervals.length; k += 1) {
      if (intervals[k][0] <= curHi) {
        if (intervals[k][1] > curHi) curHi = intervals[k][1];
      } else {
        duplicateLengthMm += curHi - curLo;
        curLo = intervals[k][0];
        curHi = intervals[k][1];
      }
    }
    duplicateLengthMm += curHi - curLo;
  }

  return {
    duplicateLengthMm: Number(duplicateLengthMm.toFixed(4)),
    duplicateRatio: totalLen > 0 ? Number((duplicateLengthMm / totalLen).toFixed(4)) : 0,
    duplicatePairs,
    duplicateSegments,
  };
}

/**
 * 在填充/光栅刀路中区分「平行等距成组的扫描填充线」与「轮廓描边/其他出光线段」，
 * 并检出所有不属于扫描填充、却落在应刻区域真实外边界内部的「内部重复描线」（方向不限）。
 *
 * 区分依据（与 G-code 生成实现无关，纯几何判据）：
 * 1. 主扫描角 θ_scan：按出光长度直方图找到主方向（精度 1°），夹角 > 2° 的线段必非扫描线；
 * 2. 多方向连续链排除：扫描线两端由关光空走/滑行隔开（最多接极短的 ≤ 2×线距 换行短步）；
 *    若某线段与其他非主方向的长出光边（> 2×线距）首尾连续相接（如矩形/多边形闭合描边），即使其方向碰巧平行于扫描角，也判定为描边；
 * 3. 等距格点检验：真正扫描线的法向坐标构成间距为 lineSpacingMm（容差 ±0.015 mm）的平行行族（至少 4 行成组、覆盖总出光 ≥ 35%）。
 */
export function detectInteriorNonScanlineStrokes(segments, {
  expectedMask,
  distInsideExpectedPx,
  grid,
  lineSpacingMm = 0.1,
  edgeBandMm = 0.22,
} = {}) {
  const empty = {
    hasScanlinePattern: false,
    scanAngleDeg: null,
    scanlineCount: 0,
    nonScanlineCount: 0,
    interiorStrokeLengthMm: 0,
    interiorStrokeSegments: [],
    basis: "未检测到平行等距扫描线族（如沿轮廓填模式），跳过扫描/描边分离",
  };
  const n = segments.length;
  if (n < 4) return empty;

  // 1. 长度加权角度直方图（0..179°）
  const bins = new Float64Array(180);
  const segMeta = new Array(n);
  let totalLen = 0;
  for (let i = 0; i < n; i += 1) {
    const s = segments[i];
    const dx = s.x2 - s.x1;
    const dy = s.y2 - s.y1;
    const len = Math.hypot(dx, dy);
    totalLen += len;
    let ang = Math.atan2(dy, dx);
    if (ang < 0) ang += Math.PI;
    if (ang >= Math.PI) ang -= Math.PI;
    const deg = Math.min(179, Math.floor((ang * 180) / Math.PI));
    bins[deg] += len;
    segMeta[i] = { len, ang, deg };
  }
  if (totalLen <= 1e-6) return empty;

  let bestBin = 0;
  for (let b = 1; b < 180; b += 1) {
    if (bins[b] > bins[bestBin]) bestBin = b;
  }

  // 在主峰 ±2° 内计算精确主扫描角 θ_scan（双倍角矢量平均处理 0°/180° 环绕）
  let sumCos2 = 0;
  let sumSin2 = 0;
  let alignedLen = 0;
  for (let i = 0; i < n; i += 1) {
    const diff = Math.min(
      Math.abs(segMeta[i].deg - bestBin),
      180 - Math.abs(segMeta[i].deg - bestBin),
    );
    if (diff <= 2) {
      sumCos2 += segMeta[i].len * Math.cos(2 * segMeta[i].ang);
      sumSin2 += segMeta[i].len * Math.sin(2 * segMeta[i].ang);
      alignedLen += segMeta[i].len;
    }
  }
  if (alignedLen / totalLen < 0.35) return empty;

  let scanAngle = 0.5 * Math.atan2(sumSin2, sumCos2);
  if (scanAngle < 0) scanAngle += Math.PI;
  const dirX = Math.cos(scanAngle);
  const dirY = Math.sin(scanAngle);
  const normX = -dirY;
  const normY = dirX;
  const angleSinTol = Math.sin((2.5 * Math.PI) / 180); // 2.5°

  const isParallel = new Uint8Array(n);
  for (let i = 0; i < n; i += 1) {
    const s = segments[i];
    if (segMeta[i].len <= 1e-9) continue;
    const cross = Math.abs(((s.x2 - s.x1) * dirY - (s.y2 - s.y1) * dirX) / segMeta[i].len);
    if (cross <= angleSinTol) isParallel[i] = 1;
  }

  // 2. 将首尾相连的出光线段分链：若同一连续出光链包含长度 > 2*lineSpacingMm 的非平行边，则整条链属于描边轮廓
  const chainOf = new Int32Array(n);
  const chainHasLongNonParallel = [];
  const connectTol = 0.01;
  const longNonParallelMm = Math.max(lineSpacingMm * 2.2, 0.25);
  let curChain = 0;
  chainHasLongNonParallel.push(!isParallel[0] && segMeta[0].len > longNonParallelMm);
  chainOf[0] = 0;
  for (let i = 1; i < n; i += 1) {
    const prev = segments[i - 1];
    const cur = segments[i];
    const connected = Math.hypot(cur.x1 - prev.x2, cur.y1 - prev.y2) <= connectTol;
    if (!connected) {
      curChain += 1;
      chainHasLongNonParallel.push(false);
    }
    chainOf[i] = curChain;
    if (!isParallel[i] && segMeta[i].len > longNonParallelMm) {
      chainHasLongNonParallel[curChain] = true;
    }
  }

  // 3. 在候选平行扫描线段中按法向坐标聚类行，核验是否存在间距 = lineSpacingMm 的等距行族
  const rowKeys = [];
  const rowCoordOfSeg = new Float64Array(n);
  const candidateRows = new Map();
  for (let i = 0; i < n; i += 1) {
    if (!isParallel[i] || chainHasLongNonParallel[chainOf[i]]) continue;
    const s = segments[i];
    const p = ((s.x1 + s.x2) / 2) * normX + ((s.y1 + s.y2) / 2) * normY;
    rowCoordOfSeg[i] = p;
    const bucket = Math.round(p / 0.005);
    if (!candidateRows.has(bucket)) {
      candidateRows.set(bucket, p);
      rowKeys.push(p);
    }
  }
  rowKeys.sort((a, b) => a - b);

  // 合并间距 <= 0.01 mm 的同一行坐标
  const uniqueRows = [];
  for (const p of rowKeys) {
    if (uniqueRows.length === 0 || p - uniqueRows[uniqueRows.length - 1] > 0.01) {
      uniqueRows.push(p);
    }
  }

  // 检查哪些行具有间距为 1× 或 2× lineSpacingMm（容差 ±0.015 mm）的等距邻居行
  const spacingTol = Math.max(0.015, lineSpacingMm * 0.15);
  const onLatticeRow = new Set();
  for (let r = 0; r < uniqueRows.length; r += 1) {
    const pr = uniqueRows[r];
    let hasNeighbor = false;
    for (let k = Math.max(0, r - 4); k <= Math.min(uniqueRows.length - 1, r + 4); k += 1) {
      if (k === r) continue;
      const diff = Math.abs(uniqueRows[k] - pr);
      if (Math.abs(diff - lineSpacingMm) <= spacingTol || Math.abs(diff - 2 * lineSpacingMm) <= spacingTol) {
        hasNeighbor = true;
        break;
      }
    }
    if (hasNeighbor) onLatticeRow.add(r);
  }
  if (onLatticeRow.size < 4) return empty;

  const isScanline = new Uint8Array(n);
  let scanlineCount = 0;
  let nonScanlineCount = 0;
  for (let i = 0; i < n; i += 1) {
    if (isParallel[i] && !chainHasLongNonParallel[chainOf[i]]) {
      const p = rowCoordOfSeg[i];
      // 二分找最近的 uniqueRows 索引
      let lo = 0;
      let hi = uniqueRows.length - 1;
      while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (uniqueRows[mid] < p) lo = mid + 1;
        else hi = mid;
      }
      let matched = false;
      for (const idx of [lo - 1, lo, lo + 1]) {
        if (idx >= 0 && idx < uniqueRows.length && onLatticeRow.has(idx) && Math.abs(uniqueRows[idx] - p) <= 0.015) {
          matched = true;
          break;
        }
      }
      if (matched) {
        isScanline[i] = 1;
        scanlineCount += 1;
        continue;
      }
    }
    nonScanlineCount += 1;
  }

  // 4. 检测所有非扫描出光线段中落在应刻区域内部（距合并后外边界/孔边 > edgeBandMm）的子段
  const { width, height, pixelMm } = grid;
  const edgeBandPx = edgeBandMm * grid.pxPerMm;
  const sampleStepMm = Math.min(pixelMm, 0.05);
  let interiorStrokeLengthMm = 0;
  const interiorStrokeSegments = [];
  const strokeSegments = [];

  for (let i = 0; i < n; i += 1) {
    if (isScanline[i]) continue;
    const s = segments[i];
    strokeSegments.push(s);
    const len = segMeta[i].len;
    if (len <= 1e-6) continue;
    const steps = Math.max(1, Math.ceil(len / sampleStepMm));
    const stepLen = len / steps;

    let runStart = null;
    for (let k = 0; k <= steps; k += 1) {
      const t = k / steps;
      const x = s.x1 + (s.x2 - s.x1) * t;
      const y = s.y1 + (s.y2 - s.y1) * t;
      const [gc, gr] = mmToGrid(grid, x, y);
      const col = Math.round(gc);
      const row = Math.round(gr);
      let isDeepInterior = false;
      if (col >= 0 && col < width && row >= 0 && row < height) {
        const idx = row * width + col;
        if (expectedMask[idx] && distInsideExpectedPx[idx] > edgeBandPx) {
          isDeepInterior = true;
        }
      }
      if (isDeepInterior) {
        if (runStart === null) runStart = [x, y];
        if (k < steps) interiorStrokeLengthMm += stepLen;
      } else if (runStart !== null) {
        const prevT = Math.max(0, (k - 1) / steps);
        const ex = s.x1 + (s.x2 - s.x1) * prevT;
        const ey = s.y1 + (s.y2 - s.y1) * prevT;
        if (Math.hypot(ex - runStart[0], ey - runStart[1]) >= 0.05 && interiorStrokeSegments.length < 2000) {
          interiorStrokeSegments.push({ x1: runStart[0], y1: runStart[1], x2: ex, y2: ey });
        }
        runStart = null;
      }
    }
    if (runStart !== null) {
      if (Math.hypot(s.x2 - runStart[0], s.y2 - runStart[1]) >= 0.05 && interiorStrokeSegments.length < 2000) {
        interiorStrokeSegments.push({ x1: runStart[0], y1: runStart[1], x2: s.x2, y2: s.y2 });
      }
    }
  }

  return {
    hasScanlinePattern: true,
    scanAngleDeg: Number(((scanAngle * 180) / Math.PI).toFixed(1)),
    scanlineCount,
    nonScanlineCount,
    interiorStrokeLengthMm: Number(interiorStrokeLengthMm.toFixed(4)),
    interiorStrokeSegments,
    strokeSegments,
    basis: `主扫描角 ${((scanAngle * 180) / Math.PI).toFixed(1)}°（${onLatticeRow.size} 条间距 ${lineSpacingMm.toFixed(2)} mm 等距行族，扫描段 ${scanlineCount} 条 / 非扫描段 ${nonScanlineCount} 条）；非扫描段距合并外边界 > ${edgeBandMm.toFixed(2)} mm 判内部重复描线`,
  };
}

/** 描边里离每一条“该描的线”都超过容差的部分：没要描边的图形被描了，或白色留白四周多描了一圈。 */
export function detectUnexpectedStrokes(strokeSegments, expectedStrokes, { toleranceMm, stepMm = 0.05 }) {
  const edges = expectedStrokes.flatMap((line) => line.slice(1).map((end, i) => [line[i], end]));
  const nearExpected = (x, y) =>
    edges.some(([[x1, y1], [x2, y2]]) => {
      const dx = x2 - x1;
      const dy = y2 - y1;
      const lenSq = dx * dx + dy * dy;
      const t = lenSq > 0 ? Math.max(0, Math.min(1, ((x - x1) * dx + (y - y1) * dy) / lenSq)) : 0;
      return Math.hypot(x - x1 - t * dx, y - y1 - t * dy) <= toleranceMm;
    });
  let lengthMm = 0;
  const unexpected = [];
  for (const s of strokeSegments) {
    const len = Math.hypot(s.x2 - s.x1, s.y2 - s.y1);
    const steps = Math.max(1, Math.ceil(len / stepMm));
    const at = (t) => [s.x1 + (s.x2 - s.x1) * t, s.y1 + (s.y2 - s.y1) * t];
    for (let k = 0; k < steps; k += 1) {
      if (nearExpected(...at((k + 0.5) / steps))) continue;
      lengthMm += len / steps;
      const [x1, y1] = at(k / steps);
      const [x2, y2] = at((k + 1) / steps);
      unexpected.push({ x1, y1, x2, y2 });
    }
  }
  return { lengthMm: Number(lengthMm.toFixed(4)), segments: unexpected };
}

// ---------- 6. 容差定义（含明确物理/算法依据，绝不为了通过而放宽） ----------

export function buildTolerances({
  compareKind, // "outline" | "fill"
  sourceKind = "draw", // "draw" | "svg" | "text" | "image"
  lineSpacingMm = 0.1,
  spotWidthMm = 0.12,
  pixelMm = 0.05,
  expectedPasses = 1,
}) {
  const isText = sourceKind === "text";
  const isSvg = sourceKind === "svg";
  const isImage = sourceKind === "image";

  // 物理容差依据：
  // - 采样像素分辨率：pixelMm (约 0.05 mm，对角半像素 0.035 mm)
  // - 曲线拆折线误差：draw 0.05 画板单位 (≤0.02 mm)，SVG 0.05 mm 采样 + 0.01 mm 简化，字体 0.02 mm 细分
  // - 光斑与排线间距：lineSpacingMm (默认 0.10 mm) 与 spotWidthMm (默认 0.12 mm)
  const sizeAbsMm = isText ? 0.30 : (isImage ? 0.25 : 0.20);
  const sizeRel = isText ? 0.02 : (isImage ? 0.02 : 0.015);
  const positionMm = isText ? 0.40 : (isImage ? 0.35 : 0.30);
  const maxContourDistMm = isText
    ? 0.45
    : isSvg
      ? 0.40
      : isImage
        ? 0.40
        : 0.30;
  const edgeBandMm = Number((Math.max(lineSpacingMm, spotWidthMm) + pixelMm * 2).toFixed(4));
  // M5：填充参照物已按光斑半宽（spotWidthMm / 2）外扩以抵消正常边界光斑外扩，
  // 因此总漏刻/多刻面积容差可收紧至 4%（文字受跨引擎字形微调影响取 5%），不再用 12% 宽松线掩盖细笔画真多刻。
  const fillMissingRatio = isText ? 0.05 : 0.04;
  const fillExtraRatio = isText ? 0.05 : 0.04;
  const interiorMissingRatio = isText ? 0.03 : 0.015;
  const exteriorExtraRatio = isText ? 0.03 : 0.015;
  const fillMaxExtraDistMm = isText ? 0.55 : 0.45;
  const fillMaxMissingDistMm = isText ? 0.55 : 0.45;
  const holeBurnedRatio = isText ? 0.08 : 0.05;
  const holeBurnedMinMm2 = 0.10;
  const duplicateRatio = expectedPasses > 1 ? 1.0 : 0.02;
  const duplicateMinMm = expectedPasses > 1 ? Infinity : 0.50;

  return {
    compareKind,
    sourceKind,
    lineSpacingMm,
    spotWidthMm,
    pixelMm: Number(pixelMm.toFixed(4)),
    sizeAbsMm,
    sizeRel,
    positionMm,
    maxContourDistMm,
    edgeBandMm,
    fillMissingRatio,
    fillExtraRatio,
    interiorMissingRatio,
    exteriorExtraRatio,
    fillMaxExtraDistMm,
    fillMaxMissingDistMm,
    holeBurnedRatio,
    holeBurnedMinMm2,
    duplicateRatio,
    duplicateMinMm,
    basis: [
      `采样分辨率 ${pixelMm.toFixed(3)} mm/px`,
      `光斑宽度 ${spotWidthMm.toFixed(2)} mm（填充参照物先按半宽 ${(spotWidthMm / 2).toFixed(3)} mm 外扩后再比总面积，总面积容差 ${(fillExtraRatio * 100).toFixed(0)}%）/ 线间距 ${lineSpacingMm.toFixed(2)} mm`,
      isSvg
        ? "SVG 路径采样 0.05 mm + 折线简化 0.01 mm + 浏览器抗锯齿边缘"
        : isText
          ? "字形曲线细分 0.02 mm + 浏览器渲染器与 ttf-parser 微调差异"
          : isImage
            ? "光栅像素网格步距与重采样边缘 ±1 像素"
            : "解析几何折线/圆角曲线弦高误差 ≤ 0.02 mm + G-code 三位小数舍入",
    ].join("；"),
  };
}

// ---------- 7. 主比对函数 ----------

function quantileSorted(sorted, q) {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.floor((sorted.length - 1) * q)));
  return sorted[idx];
}

function maxOutOfGridDistance(segments, expectedBounds) {
  if (!expectedBounds) return 0;
  let maxDist = 0;
  for (const s of segments) {
    for (const [x, y] of [[s.x1, s.y1], [s.x2, s.y2]]) {
      const dx = x < expectedBounds.minX ? expectedBounds.minX - x : x > expectedBounds.maxX ? x - expectedBounds.maxX : 0;
      const dy = y < expectedBounds.minY ? expectedBounds.minY - y : y > expectedBounds.maxY ? y - expectedBounds.maxY : 0;
      const d = Math.hypot(dx, dy);
      if (d > maxDist) maxDist = d;
    }
  }
  return maxDist;
}

/**
 * 执行应刻参照物与实际 G-code 出光段的全面几何比对，并返回结构化指标、失败原因与用于画差异图的掩码。
 *
 * expected:
 * - { kind: "outline", polylines?, mask?, maskW?, maskH?, bounds }
 * - { kind: "fill", rings?, polylines?, mask?, maskW?, maskH?, bounds, whiteOcclusionPolygons?, whiteOcclusionMask? }
 */
export function compareGeometry({
  expected,
  actualParsed,
  sourceKind = "draw",
  lineSpacingMm = 0.1,
  spotWidthMm = null,
  expectedPasses = 1,
  pxPerMm = 20,
  maxGridSide = 1400,
}) {
  const failures = [];
  if (!expected || !expected.bounds) {
    throw new Error("参照物缺少有效图形范围（expected.bounds）");
  }
  const expBounds = expected.bounds;
  if (!(expBounds.width >= 0 && expBounds.height >= 0) || (expBounds.width === 0 && expBounds.height === 0)) {
    throw new Error("参照物尺寸为 0，无法比对");
  }

  const segments = actualParsed?.segments || [];
  if (segments.length === 0 || !actualParsed?.bounds || actualParsed.stats?.totalBurnLengthMm <= 1e-6) {
    return {
      passed: false,
      status: "failed",
      compareKind: expected.kind,
      failures: ["G-code 中没有任何有效出光运动段（空刀路或全程未出光）"],
      metrics: {
        burnSegments: 0,
        totalBurnLengthMm: 0,
        expectedWidthMm: Number(expBounds.width.toFixed(3)),
        expectedHeightMm: Number(expBounds.height.toFixed(3)),
        actualWidthMm: 0,
        actualHeightMm: 0,
      },
      tolerances: null,
      diffData: null,
    };
  }

  const actBounds = actualParsed.bounds;
  const effectiveSpotMm = spotWidthMm ?? Math.max(lineSpacingMm * 1.2, 0.12);
  const spotRadiusMm = effectiveSpotMm / 2;

  // 物理栅格覆盖 expected ∪ actual，同时限制异常离群坐标撑爆内存
  const clampPad = Math.max(12, Math.max(expBounds.width, expBounds.height) * 0.6);
  const gridBounds = {
    minX: Math.min(expBounds.minX, Math.max(expBounds.minX - clampPad, actBounds.minX)),
    minY: Math.min(expBounds.minY, Math.max(expBounds.minY - clampPad, actBounds.minY)),
    maxX: Math.max(expBounds.maxX, Math.min(expBounds.maxX + clampPad, actBounds.maxX)),
    maxY: Math.max(expBounds.maxY, Math.min(expBounds.maxY + clampPad, actBounds.maxY)),
  };
  const grid = createPhysicalGrid(gridBounds, { pxPerMm, marginMm: 1.5, maxGridSide });
  const { width, height, pixelMm } = grid;
  const pxAreaMm2 = pixelMm * pixelMm;
  const tolerances = buildTolerances({
    compareKind: expected.kind,
    sourceKind,
    lineSpacingMm,
    spotWidthMm: effectiveSpotMm,
    pixelMm,
    expectedPasses,
  });

  // 1. 构建应刻掩码（与实际刀路位于同一物理栅格）
  let expectedMask = new Uint8Array(width * height);
  if (expected.mask) {
    expectedMask = projectSourceMaskToGrid(expected.mask, expected.maskW, expected.maskH, expBounds, grid);
  } else if (expected.kind === "outline") {
    expectedMask = rasterizePolylinesToMask(expected.polylines || [], grid);
  } else {
    // fill: 支持按画家顺序叠加的 ops（fill / erase / stroke）或简单 rings
    if (Array.isArray(expected.paintOps)) {
      for (const op of expected.paintOps) {
        if (op.type === "fill") {
          fillPolygonsOnGrid(op.rings, grid, expectedMask, { rule: op.rule || "evenodd", paintValue: 1 });
        } else if (op.type === "erase") {
          fillPolygonsOnGrid(op.rings, grid, expectedMask, { rule: op.rule || "evenodd", paintValue: 0 });
        } else if (op.type === "stroke") {
          const lineMask = rasterizePolylinesToMask(op.polylines, grid);
          const halfW = Math.max((op.widthMm ?? effectiveSpotMm) / 2, pixelMm * 0.6);
          const dilated = dilateMaskByMm(lineMask, grid, halfW);
          const pv = op.erase ? 0 : 1;
          for (let i = 0; i < expectedMask.length; i += 1) {
            if (dilated[i]) expectedMask[i] = pv;
          }
        }
      }
    } else if (Array.isArray(expected.rings)) {
      fillPolygonsOnGrid(expected.rings, grid, expectedMask, { rule: expected.fillRule || "evenodd", paintValue: 1 });
    }
    if (Array.isArray(expected.openPolylines) && expected.openPolylines.length > 0) {
      const openMask = dilateMaskByMm(rasterizePolylinesToMask(expected.openPolylines, grid), grid, spotRadiusMm);
      for (let i = 0; i < expectedMask.length; i += 1) {
        if (openMask[i]) expectedMask[i] = 1;
      }
    }
  }

  let expectedWhiteOcclusionMask = null;
  if (expected.whiteOcclusionMask) {
    expectedWhiteOcclusionMask = projectSourceMaskToGrid(
      expected.whiteOcclusionMask,
      expected.maskW,
      expected.maskH,
      expBounds,
      grid,
    );
  } else if (Array.isArray(expected.whiteOcclusionRings) && expected.whiteOcclusionRings.length > 0) {
    expectedWhiteOcclusionMask = new Uint8Array(width * height);
    fillPolygonsOnGrid(expected.whiteOcclusionRings, grid, expectedWhiteOcclusionMask, { rule: "evenodd", paintValue: 1 });
    // 只保留真正属于未刻（遮挡生效）的区域
    for (let i = 0; i < expectedWhiteOcclusionMask.length; i += 1) {
      if (expectedMask[i]) expectedWhiteOcclusionMask[i] = 0;
    }
  }

  // 2. 光栅化实际 G-code 出光段
  const { mask: actualCenterMask, clippedCount } = rasterizeSegmentsToMask(segments, grid);
  const distToActualCenterPx = exactEuclideanDistanceTransform(actualCenterMask, width, height);
  const actualBurnMask = new Uint8Array(width * height);
  const spotRadPx = spotRadiusMm * grid.pxPerMm;
  for (let i = 0; i < actualBurnMask.length; i += 1) {
    if (distToActualCenterPx[i] <= spotRadPx) actualBurnMask[i] = 1;
  }

  // 3. 尺寸与位置比对
  const expStats = computeMaskBoundsAndCentroid(expectedMask, grid);
  const actCompareMask = expected.kind === "fill" ? actualBurnMask : actualCenterMask;
  const actStats = computeMaskBoundsAndCentroid(actCompareMask, grid);

  if (expStats.count === 0) {
    throw new Error("应刻参照物光栅化后有效像素为 0");
  }

  const widthErrMm = Math.abs(actBounds.width - expBounds.width);
  const heightErrMm = Math.abs(actBounds.height - expBounds.height);
  const widthTolMm = Math.max(tolerances.sizeAbsMm, expBounds.width * tolerances.sizeRel);
  const heightTolMm = Math.max(tolerances.sizeAbsMm, expBounds.height * tolerances.sizeRel);
  const widthErrPct = expBounds.width > 1e-6 ? (widthErrMm / expBounds.width) * 100 : 0;
  const heightErrPct = expBounds.height > 1e-6 ? (heightErrMm / expBounds.height) * 100 : 0;

  if (widthErrMm > widthTolMm) {
    failures.push(
      `宽度偏差过大：应刻 ${expBounds.width.toFixed(2)} mm，实刻 ${actBounds.width.toFixed(2)} mm（差 ${widthErrMm.toFixed(2)} mm / ${widthErrPct.toFixed(1)}%，容差 ${widthTolMm.toFixed(2)} mm）`,
    );
  }
  if (heightErrMm > heightTolMm) {
    failures.push(
      `高度偏差过大：应刻 ${expBounds.height.toFixed(2)} mm，实刻 ${actBounds.height.toFixed(2)} mm（差 ${heightErrMm.toFixed(2)} mm / ${heightErrPct.toFixed(1)}%，容差 ${heightTolMm.toFixed(2)} mm）`,
    );
  }

  const expCx = (expBounds.minX + expBounds.maxX) / 2;
  const expCy = (expBounds.minY + expBounds.maxY) / 2;
  const actCx = (actBounds.minX + actBounds.maxX) / 2;
  const actCy = (actBounds.minY + actBounds.maxY) / 2;
  const centerOffsetMm = Math.hypot(actCx - expCx, actCy - expCy);
  const centroidOffsetMm = expStats.centroid && actStats.centroid
    ? Math.hypot(actStats.centroid.x - expStats.centroid.x, actStats.centroid.y - expStats.centroid.y)
    : Infinity;

  if (centerOffsetMm > tolerances.positionMm) {
    failures.push(
      `外框中心位置偏移过大：偏移 ${centerOffsetMm.toFixed(2)} mm（Δx=${(actCx - expCx).toFixed(2)}, Δy=${(actCy - expCy).toFixed(2)}，容差 ${tolerances.positionMm.toFixed(2)} mm）`,
    );
  }
  if (clippedCount > 0) {
    failures.push(`实刻刀路存在严重越界/离群坐标点（${clippedCount} 采样点超出比对画布）`);
  }

  // 4. 方向/镜像/上下颠倒/旋转检查
  const orientation = detectOrientationMismatch(expectedMask, actCompareMask, grid, expBounds, actBounds);
  if (orientation.suspectedTransform) {
    failures.push(
      `检测到方向错误：疑似${orientation.suspectedLabel}（正常方向相似度 ${(orientation.identityScore * 100).toFixed(1)}%，${orientation.suspectedLabel}相似度 ${(orientation.bestAlternativeScore * 100).toFixed(1)}%）`,
    );
  }

  // 5. 轮廓类 vs 填充类核心几何比对
  const distToExpectedPx = exactEuclideanDistanceTransform(expectedMask, width, height);
  const outOfGridMaxDist = clippedCount > 0 ? maxOutOfGridDistance(segments, expBounds) : 0;

  let contourMetrics = null;
  let fillMetrics = null;
  let holeReports = [];
  let whiteOcclusionReport = null;
  let expectedBurnMask = expectedMask;

  if (expected.kind === "outline") {
    const expToAct = [];
    const actToExp = [];
    let expHit = 0;
    let actHit = 0;
    for (let i = 0; i < expectedMask.length; i += 1) {
      if (expectedMask[i]) {
        const dMm = distToActualCenterPx[i] * pixelMm;
        expToAct.push(dMm);
        if (dMm <= tolerances.maxContourDistMm) expHit += 1;
      }
      if (actualCenterMask[i]) {
        const dMm = distToExpectedPx[i] * pixelMm;
        actToExp.push(dMm);
        if (dMm <= tolerances.maxContourDistMm) actHit += 1;
      }
    }
    expToAct.sort((a, b) => a - b);
    actToExp.sort((a, b) => a - b);
    const maxMissingDistMm = expToAct.length > 0 ? expToAct[expToAct.length - 1] : Infinity;
    const maxExtraDistMm = Math.max(actToExp.length > 0 ? actToExp[actToExp.length - 1] : Infinity, outOfGridMaxDist);
    const meanMissingDistMm = expToAct.length > 0 ? expToAct.reduce((s, v) => s + v, 0) / expToAct.length : Infinity;
    const meanExtraDistMm = actToExp.length > 0 ? actToExp.reduce((s, v) => s + v, 0) / actToExp.length : Infinity;
    const p99MissingDistMm = quantileSorted(expToAct, 0.99);
    const p99ExtraDistMm = quantileSorted(actToExp, 0.99);
    const hausdorffMm = Math.max(maxMissingDistMm, maxExtraDistMm);
    const expectedCoverage = expToAct.length > 0 ? expHit / expToAct.length : 0;
    const actualMatch = actToExp.length > 0 ? actHit / actToExp.length : 0;

    contourMetrics = {
      maxMissingDistMm: Number(maxMissingDistMm.toFixed(3)),
      maxExtraDistMm: Number(maxExtraDistMm.toFixed(3)),
      hausdorffMm: Number(hausdorffMm.toFixed(3)),
      p99MissingDistMm: Number(p99MissingDistMm.toFixed(3)),
      p99ExtraDistMm: Number(p99ExtraDistMm.toFixed(3)),
      meanMissingDistMm: Number(meanMissingDistMm.toFixed(3)),
      meanExtraDistMm: Number(meanExtraDistMm.toFixed(3)),
      expectedCoverage: Number(expectedCoverage.toFixed(4)),
      actualMatch: Number(actualMatch.toFixed(4)),
    };

    if (maxMissingDistMm > tolerances.maxContourDistMm) {
      failures.push(
        `轮廓漏刻（该刻的没刻）：最大偏差 ${maxMissingDistMm.toFixed(3)} mm（P99=${p99MissingDistMm.toFixed(3)} mm，容差 ${tolerances.maxContourDistMm.toFixed(2)} mm）`,
      );
    }
    if (maxExtraDistMm > tolerances.maxContourDistMm) {
      failures.push(
        `轮廓多刻（不该刻的刻了）：最大偏差 ${maxExtraDistMm.toFixed(3)} mm（P99=${p99ExtraDistMm.toFixed(3)} mm，容差 ${tolerances.maxContourDistMm.toFixed(2)} mm）`,
      );
    }
  } else {
    // 填充 / 光栅模式：
    // M5：把有限光斑半宽（spotRadiusMm）外扩算进应刻参照物（expectedBurnMask），
    // 使双方都在同一光斑口径下比对漏刻/多刻总面积；外部越界距离、内部漏刻与孔洞仍严格对照未外扩的原始几何 expectedMask。
    expectedBurnMask = new Uint8Array(expectedMask.length);
    for (let i = 0; i < expectedMask.length; i += 1) {
      if (distToExpectedPx[i] <= spotRadPx) expectedBurnMask[i] = 1;
    }

    const invExpected = new Uint8Array(expectedMask.length);
    for (let i = 0; i < expectedMask.length; i += 1) invExpected[i] = expectedMask[i] ? 0 : 1;
    const distInsideExpectedPx = exactEuclideanDistanceTransform(invExpected, width, height);
    const distToActualBurnPx = exactEuclideanDistanceTransform(actualBurnMask, width, height);

    let rawExpectedPx = 0;
    let expectedPx = 0;
    let actualPx = 0;
    let matchedPx = 0;
    let missingPx = 0;
    let extraPx = 0;
    let interiorExpectedPx = 0;
    let interiorMissingPx = 0;
    let exteriorExtraPx = 0;
    let maxExtraDistMm = outOfGridMaxDist;
    let maxMissingDistMm = 0;

    const edgeBandPx = tolerances.edgeBandMm * grid.pxPerMm;
    for (let i = 0; i < expectedMask.length; i += 1) {
      const eRaw = expectedMask[i] === 1;
      const eBurn = expectedBurnMask[i] === 1;
      const a = actualBurnMask[i] === 1;
      if (eRaw) {
        rawExpectedPx += 1;
        const dMiss = distToActualBurnPx[i] * pixelMm;
        if (dMiss > maxMissingDistMm) maxMissingDistMm = dMiss;
        if (distInsideExpectedPx[i] > edgeBandPx) {
          interiorExpectedPx += 1;
          if (!a) interiorMissingPx += 1;
        }
      }
      if (eBurn) expectedPx += 1;
      if (a) actualPx += 1;
      if (eBurn && a) matchedPx += 1;
      else if (eBurn && !a) missingPx += 1;
      else if (!eBurn && a) {
        extraPx += 1;
        if (distToExpectedPx[i] > edgeBandPx) exteriorExtraPx += 1;
      }
      if (actualCenterMask[i] && !eRaw) {
        const dExt = distToExpectedPx[i] * pixelMm;
        if (dExt > maxExtraDistMm) maxExtraDistMm = dExt;
      }
    }

    const rawExpectedAreaMm2 = rawExpectedPx * pxAreaMm2;
    const expectedAreaMm2 = expectedPx * pxAreaMm2;
    const actualAreaMm2 = actualPx * pxAreaMm2;
    const missingAreaMm2 = missingPx * pxAreaMm2;
    const extraAreaMm2 = extraPx * pxAreaMm2;
    const interiorMissingMm2 = interiorMissingPx * pxAreaMm2;
    const exteriorExtraMm2 = exteriorExtraPx * pxAreaMm2;
    const missingRatio = expectedPx > 0 ? missingPx / expectedPx : 1;
    const extraRatio = expectedPx > 0 ? extraPx / expectedPx : 1;
    const interiorMissingRatio = interiorExpectedPx > 0 ? interiorMissingPx / interiorExpectedPx : 0;
    const unionPx = matchedPx + missingPx + extraPx;
    const iou = unionPx > 0 ? matchedPx / unionPx : 0;

    fillMetrics = {
      rawExpectedAreaMm2: Number(rawExpectedAreaMm2.toFixed(3)),
      expectedAreaMm2: Number(expectedAreaMm2.toFixed(3)),
      actualAreaMm2: Number(actualAreaMm2.toFixed(3)),
      missingAreaMm2: Number(missingAreaMm2.toFixed(3)),
      extraAreaMm2: Number(extraAreaMm2.toFixed(3)),
      missingRatio: Number(missingRatio.toFixed(4)),
      extraRatio: Number(extraRatio.toFixed(4)),
      interiorMissingMm2: Number(interiorMissingMm2.toFixed(3)),
      interiorMissingRatio: Number(interiorMissingRatio.toFixed(4)),
      exteriorExtraMm2: Number(exteriorExtraMm2.toFixed(3)),
      maxMissingDistMm: Number(maxMissingDistMm.toFixed(3)),
      maxExtraDistMm: Number(maxExtraDistMm.toFixed(3)),
      iou: Number(iou.toFixed(4)),
      spotDilatedRadiusMm: Number(spotRadiusMm.toFixed(4)),
    };

    if (missingRatio > tolerances.fillMissingRatio) {
      failures.push(
        `填充漏刻面积过大：漏刻 ${missingAreaMm2.toFixed(2)} mm²（占比 ${(missingRatio * 100).toFixed(1)}%，容差 ${(tolerances.fillMissingRatio * 100).toFixed(1)}%）`,
      );
    }
    if (extraRatio > tolerances.fillExtraRatio) {
      failures.push(
        `填充多刻面积过大：多刻 ${extraAreaMm2.toFixed(2)} mm²（占应刻 ${(extraRatio * 100).toFixed(1)}%，容差 ${(tolerances.fillExtraRatio * 100).toFixed(1)}%）`,
      );
    }
    const intMissLimitMm2 = Math.max(0.25, expectedAreaMm2 * tolerances.interiorMissingRatio);
    if (interiorMissingMm2 > intMissLimitMm2) {
      failures.push(
        `图形内部存在明显漏刻：内部漏刻 ${interiorMissingMm2.toFixed(2)} mm²（超边缘带 ${tolerances.edgeBandMm.toFixed(2)} mm，上限 ${intMissLimitMm2.toFixed(2)} mm²）`,
      );
    }
    const extExtraLimitMm2 = Math.max(0.25, expectedAreaMm2 * tolerances.exteriorExtraRatio);
    if (exteriorExtraMm2 > extExtraLimitMm2) {
      failures.push(
        `图形外部存在明显多刻：外部多刻 ${exteriorExtraMm2.toFixed(2)} mm²（超边缘带 ${tolerances.edgeBandMm.toFixed(2)} mm，上限 ${extExtraLimitMm2.toFixed(2)} mm²）`,
      );
    }
    if (maxExtraDistMm > tolerances.fillMaxExtraDistMm) {
      failures.push(
        `存在超出图形外部的多刻线条/斑块：最大外部偏差 ${maxExtraDistMm.toFixed(3)} mm（容差 ${tolerances.fillMaxExtraDistMm.toFixed(2)} mm）`,
      );
    }
    if (maxMissingDistMm > tolerances.fillMaxMissingDistMm) {
      failures.push(
        `存在明显漏刻缺口或缺失区域：最大漏刻距离 ${maxMissingDistMm.toFixed(3)} mm（容差 ${tolerances.fillMaxMissingDistMm.toFixed(2)} mm）`,
      );
    }

    // 封闭孔洞留白检查
    const holes = findEnclosedHoles(expectedMask, grid, 0.25);
    const holeSafeMarginPx = (spotRadiusMm + pixelMm * 1.5) * grid.pxPerMm;
    for (let hIdx = 0; hIdx < holes.length; hIdx += 1) {
      const h = holes[hIdx];
      let innerPx = 0;
      let burnedInnerPx = 0;
      for (const pix of h.pixels) {
        if (distToExpectedPx[pix] > holeSafeMarginPx) {
          innerPx += 1;
          if (actualBurnMask[pix]) burnedInnerPx += 1;
        }
      }
      const holeAreaMm2 = h.count * pxAreaMm2;
      const innerAreaMm2 = innerPx * pxAreaMm2;
      const burnedMm2 = burnedInnerPx * pxAreaMm2;
      const burnedRatio = innerPx > 0 ? burnedInnerPx / innerPx : 0;
      const ok = innerPx === 0 || (burnedRatio <= tolerances.holeBurnedRatio && burnedMm2 <= Math.max(tolerances.holeBurnedMinMm2, innerAreaMm2 * tolerances.holeBurnedRatio));
      holeReports.push({
        index: hIdx + 1,
        areaMm2: Number(holeAreaMm2.toFixed(3)),
        innerAreaMm2: Number(innerAreaMm2.toFixed(3)),
        burnedMm2: Number(burnedMm2.toFixed(3)),
        burnedRatio: Number(burnedRatio.toFixed(4)),
        ok,
      });
      if (!ok) {
        failures.push(
          `第 ${hIdx + 1} 个封闭孔洞被填脏/刻入：孔内已刻 ${burnedMm2.toFixed(2)} mm²（占孔内 ${(burnedRatio * 100).toFixed(1)}%，容差 ${(tolerances.holeBurnedRatio * 100).toFixed(1)}%）`,
        );
      }
    }

    // 显式白色遮挡留白检查（包括靠边不封闭的白色遮挡区域）
    if (expectedWhiteOcclusionMask) {
      let occInnerPx = 0;
      let occBurnedPx = 0;
      for (let i = 0; i < expectedWhiteOcclusionMask.length; i += 1) {
        if (!expectedWhiteOcclusionMask[i]) continue;
        if (distToExpectedPx[i] > holeSafeMarginPx) {
          occInnerPx += 1;
          if (actualBurnMask[i]) occBurnedPx += 1;
        }
      }
      const occInnerMm2 = occInnerPx * pxAreaMm2;
      const occBurnedMm2 = occBurnedPx * pxAreaMm2;
      const occRatio = occInnerPx > 0 ? occBurnedPx / occInnerPx : 0;
      const occOk = occInnerPx === 0 || (occRatio <= tolerances.holeBurnedRatio && occBurnedMm2 <= Math.max(tolerances.holeBurnedMinMm2, occInnerMm2 * tolerances.holeBurnedRatio));
      whiteOcclusionReport = {
        innerAreaMm2: Number(occInnerMm2.toFixed(3)),
        burnedMm2: Number(occBurnedMm2.toFixed(3)),
        burnedRatio: Number(occRatio.toFixed(4)),
        ok: occOk,
      };
      if (!occOk) {
        failures.push(
          `白色遮挡留白失效：白色遮挡区内被刻 ${occBurnedMm2.toFixed(2)} mm²（占比 ${(occRatio * 100).toFixed(1)}%，容差 ${(tolerances.holeBurnedRatio * 100).toFixed(1)}%）`,
        );
      }
    }
  }

  // 6. 漏图形 / 多图形（连通域匹配）
  const compLinkRadius = expected.kind === "outline" ? 0.15 : 0.10;
  const compMatchTol = Math.max(0.35, tolerances.edgeBandMm);
  const minCompPixels = Math.max(4, Math.round(0.05 / pxAreaMm2));
  const expConnMask = dilateMaskByMm(expectedMask, grid, compLinkRadius);
  const actConnMask = dilateMaskByMm(actCompareMask, grid, compLinkRadius);
  const expMatchZone = dilateMaskByMm(expectedMask, grid, compMatchTol);
  const actMatchZone = dilateMaskByMm(actCompareMask, grid, compMatchTol);
  const expComps = extractConnectedComponents(expConnMask, width, height, { eightConnected: true, minPixels: minCompPixels });
  const actComps = extractConnectedComponents(actConnMask, width, height, { eightConnected: true, minPixels: minCompPixels });

  let missingComponents = 0;
  for (const comp of expComps) {
    let hit = 0;
    for (const p of comp.pixels) if (actMatchZone[p]) hit += 1;
    if (hit / comp.count < 0.5) missingComponents += 1;
  }
  let extraComponents = 0;
  for (const comp of actComps) {
    let hit = 0;
    for (const p of comp.pixels) if (expMatchZone[p]) hit += 1;
    if (hit / comp.count < 0.5) extraComponents += 1;
  }
  if (missingComponents > 0) {
    failures.push(`检测到漏刻图形：应刻 ${expComps.length} 个连通区域，缺失 ${missingComponents} 个`);
  }
  if (extraComponents > 0) {
    failures.push(`检测到多刻图形：实刻 ${actComps.length} 个连通区域，多出 ${extraComponents} 个未在原设计中的图形`);
  }

  // 7. 重复刻检测
  // - 轮廓/切割模式：所有共线重迭均计入重复刻；
  // - 填充模式（Fill + Line）：
  //   (a) 平行等距扫描线分离：凡不属于扫描填充、却落在合并后应刻区域内部（距真实外边界 > edgeBandMm）的出光线段，
  //       不论水平/垂直/斜向，全部计入「内部重复描线」（严格绝对上限 0.50 mm）；
  //   (b) 共线重迭：紧贴外框豁免仅限真正贴着合并后外边界（distFromBoundaryMm <= boundaryBandMm）的 2 重平行扫描+描边，
  //       内部共线重迭、非扫描方向重迭或 ≥3 重覆盖均计入重复刻。
  const rawDup = detectDuplicateBurns(segments);
  let effectiveDupLengthMm = rawDup.duplicateLengthMm;
  let effectiveDupSegments = rawDup.duplicateSegments;
  let fillEdgeAdjacentMm = 0;
  let interiorStroke = null;

  if (expected.kind === "fill") {
    const invExp = new Uint8Array(expectedMask.length);
    for (let i = 0; i < expectedMask.length; i += 1) invExp[i] = expectedMask[i] ? 0 : 1;
    const distInsidePx = exactEuclideanDistanceTransform(invExp, width, height);

    interiorStroke = detectInteriorNonScanlineStrokes(segments, {
      expectedMask,
      distInsideExpectedPx: distInsidePx,
      grid,
      lineSpacingMm,
      edgeBandMm: tolerances.edgeBandMm,
    });

    if (rawDup.duplicateSegments.length > 0) {
      const boundaryBandMm = Math.max(lineSpacingMm * 1.1, pixelMm * 2);
      const trueDupSegs = [];
      let trueDupLen = 0;
      let edgeAdjLen = 0;

      for (const ds of rawDup.duplicateSegments) {
        const len = Math.hypot(ds.x2 - ds.x1, ds.y2 - ds.y1);
        if (len <= 1e-6) continue;
        const isHorizontal = Math.abs(ds.y2 - ds.y1) / len <= 0.087;
        const midX = (ds.x1 + ds.x2) / 2;
        const midY = (ds.y1 + ds.y2) / 2;
        const [mc, mr] = mmToGrid(grid, midX, midY);
        const col = Math.min(width - 1, Math.max(0, Math.round(mc)));
        const row = Math.min(height - 1, Math.max(0, Math.round(mr)));
        const idx = row * width + col;
        // 紧贴外框豁免严格只看「合并后应刻掩码」的真实外边界/孔边距离
        const distFromMergedBoundaryMm = Math.max(distInsidePx[idx], distToExpectedPx[idx]) * pixelMm;

        let coveringCount = 0;
        if (isHorizontal && distFromMergedBoundaryMm <= boundaryBandMm) {
          const ux = (ds.x2 - ds.x1) / len;
          const uy = (ds.y2 - ds.y1) / len;
          for (const s of segments) {
            const sl = Math.hypot(s.x2 - s.x1, s.y2 - s.y1);
            if (sl < 0.05) continue;
            const cross = Math.abs((s.x2 - s.x1) * uy - (s.y2 - s.y1) * ux) / sl;
            if (cross > 0.087) continue;
            const perp = Math.abs((midX - s.x1) * uy - (midY - s.y1) * ux);
            if (perp > 0.035) continue;
            const t = ((midX - s.x1) * (s.x2 - s.x1) + (midY - s.y1) * (s.y2 - s.y1)) / (sl * sl);
            if (t >= -0.05 && t <= 1.05) coveringCount += 1;
          }
        }

        if (!isHorizontal || distFromMergedBoundaryMm > boundaryBandMm || coveringCount >= 3) {
          trueDupLen += len;
          trueDupSegs.push(ds);
        } else {
          edgeAdjLen += len;
        }
      }
      effectiveDupLengthMm = Number(trueDupLen.toFixed(4));
      effectiveDupSegments = trueDupSegs;
      fillEdgeAdjacentMm = Number(edgeAdjLen.toFixed(4));
    }
  }

  const totalBurnLen = actualParsed.stats?.totalBurnLengthMm || 0;
  const effectiveDupRatio = totalBurnLen > 0 ? Number((effectiveDupLengthMm / totalBurnLen).toFixed(4)) : 0;
  const dupLimitMm = Math.max(tolerances.duplicateMinMm, totalBurnLen * tolerances.duplicateRatio);
  if (expectedPasses <= 1 && effectiveDupLengthMm > dupLimitMm) {
    failures.push(
      `检测到重复刻：共线重迭出光长度 ${effectiveDupLengthMm.toFixed(2)} mm（占总出光 ${(effectiveDupRatio * 100).toFixed(1)}%，上限 ${dupLimitMm.toFixed(2)} mm）`,
    );
  }
  const interiorStrokeLimitMm = 0.50;
  if (expectedPasses <= 1 && interiorStroke && interiorStroke.interiorStrokeLengthMm > interiorStrokeLimitMm) {
    failures.push(
      `检测到填充内部重复描线：非扫描出光线落在已填满区域内部 ${interiorStroke.interiorStrokeLengthMm.toFixed(2)} mm（共 ${interiorStroke.interiorStrokeSegments.length} 段，上限 ${interiorStrokeLimitMm.toFixed(2)} mm；${interiorStroke.basis}）`,
    );
  }
  // 参照物写明了哪些边该描时，多出来的描边单独报：它贴着填充边走，只比面积看不出来
  let unexpectedStroke = null;
  if (expected.strokePolylines && interiorStroke?.hasScanlinePattern) {
    unexpectedStroke = detectUnexpectedStrokes(interiorStroke.strokeSegments, expected.strokePolylines, {
      toleranceMm: tolerances.edgeBandMm,
    });
    if (unexpectedStroke.lengthMm > interiorStrokeLimitMm) {
      failures.push(
        `检测到多余描边：${unexpectedStroke.lengthMm.toFixed(2)} mm 描边不在任何要求描边的图形边上（上限 ${interiorStrokeLimitMm.toFixed(2)} mm）`,
      );
    }
  }
  const allHighlightedDupSegments = [
    ...effectiveDupSegments,
    ...(interiorStroke?.interiorStrokeSegments || []),
    ...(unexpectedStroke?.segments || []),
  ];

  return {
    passed: failures.length === 0,
    status: failures.length === 0 ? "passed" : "failed",
    compareKind: expected.kind,
    failures,
    tolerances,
    metrics: {
      burnSegments: segments.length,
      totalBurnLengthMm: Number((actualParsed.stats?.totalBurnLengthMm || 0).toFixed(3)),
      expectedWidthMm: Number(expBounds.width.toFixed(3)),
      expectedHeightMm: Number(expBounds.height.toFixed(3)),
      actualWidthMm: Number(actBounds.width.toFixed(3)),
      actualHeightMm: Number(actBounds.height.toFixed(3)),
      widthErrMm: Number(widthErrMm.toFixed(3)),
      heightErrMm: Number(heightErrMm.toFixed(3)),
      widthErrPct: Number(widthErrPct.toFixed(2)),
      heightErrPct: Number(heightErrPct.toFixed(2)),
      centerOffsetMm: Number(centerOffsetMm.toFixed(3)),
      centroidOffsetMm: Number.isFinite(centroidOffsetMm) ? Number(centroidOffsetMm.toFixed(3)) : null,
      orientation: {
        identityScore: orientation.identityScore,
        bestAlternative: orientation.bestAlternative,
        bestAlternativeScore: orientation.bestAlternativeScore,
        suspectedTransform: orientation.suspectedTransform,
      },
      contour: contourMetrics,
      fill: fillMetrics,
      holes: holeReports,
      whiteOcclusion: whiteOcclusionReport,
      components: {
        expected: expComps.length,
        actual: actComps.length,
        missing: missingComponents,
        extra: extraComponents,
      },
      duplicateBurn: {
        lengthMm: effectiveDupLengthMm,
        ratio: effectiveDupRatio,
        pairs: effectiveDupSegments.length,
        fillEdgeAdjacentMm,
        interiorStrokeLengthMm: interiorStroke?.interiorStrokeLengthMm ?? 0,
        interiorStrokeSegments: interiorStroke?.interiorStrokeSegments?.length ?? 0,
        scanlineClassification: interiorStroke
          ? {
              hasScanlinePattern: interiorStroke.hasScanlinePattern,
              scanAngleDeg: interiorStroke.scanAngleDeg,
              scanlineCount: interiorStroke.scanlineCount,
              nonScanlineCount: interiorStroke.nonScanlineCount,
              basis: interiorStroke.basis,
            }
          : null,
      },
      grid: {
        width,
        height,
        pxPerMm: Number(grid.pxPerMm.toFixed(2)),
      },
    },
    diffData: {
      grid,
      compareKind: expected.kind,
      expectedMask: expected.kind === "fill" ? expectedBurnMask : expectedMask,
      actualMask: actCompareMask,
      actualCenterMask,
      distToExpectedPx,
      distToActualPx: expected.kind === "fill" ? exactEuclideanDistanceTransform(actualBurnMask, width, height) : distToActualCenterPx,
      matchTolPx: (expected.kind === "outline" ? tolerances.maxContourDistMm : tolerances.edgeBandMm) * grid.pxPerMm,
      duplicateSegments: allHighlightedDupSegments,
      holes: holeReports.length > 0 ? findEnclosedHoles(expectedMask, grid, 0.25) : [],
    },
  };
}

// ---------- 8. 零依赖 RGBA PNG 编码与三联分色差异图 ----------

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) {
      c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([len, typeBuf, data, crc]);
}

/** 编码 RGBA Uint8Array 为标准无损 PNG Buffer（零第三方依赖）。 */
export function encodeRgbaPng(rgba, width, height) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // color type RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const rowStart = y * (stride + 1);
    raw[rowStart] = 0; // filter None
    Buffer.from(rgba.buffer, rgba.byteOffset + y * stride, stride).copy(raw, rowStart + 1);
  }

  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw, { level: 6 })),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

function setPixel(rgba, totalW, x, y, r, g, b, a = 255) {
  const idx = (y * totalW + x) * 4;
  rgba[idx] = r;
  rgba[idx + 1] = g;
  rgba[idx + 2] = b;
  rgba[idx + 3] = a;
}

/**
 * 渲染三联分色差异图 PNG：
 * - 左栏：应刻参考（深灰/黑；内部孔洞淡青底色提示）
 * - 中栏：实刻 G-code（深炭灰）
 * - 右栏：分色差异（绿 #16A34A = 正确命中，蓝 #2563EB = 漏刻，红 #DC2626 = 多刻，橙 #F59E0B = 重复刻高亮）
 */
export function renderDiffPng(diffData, { maxPanelSide = 700 } = {}) {
  if (!diffData || !diffData.grid) {
    // 兜底小图（如空刀路无法生成网格时）
    const w = 120;
    const h = 40;
    const rgba = new Uint8Array(w * h * 4);
    for (let i = 0; i < w * h; i += 1) {
      rgba[i * 4] = 254;
      rgba[i * 4 + 1] = 226;
      rgba[i * 4 + 2] = 226;
      rgba[i * 4 + 3] = 255;
    }
    return encodeRgbaPng(rgba, w, h);
  }

  const { grid, compareKind, expectedMask, actualMask, distToExpectedPx, distToActualPx, matchTolPx, duplicateSegments, holes } = diffData;
  const srcW = grid.width;
  const srcH = grid.height;
  const scale = Math.max(1, Math.ceil(Math.max(srcW, srcH) / maxPanelSide));
  const panelW = Math.max(1, Math.ceil(srcW / scale));
  const panelH = Math.max(1, Math.ceil(srcH / scale));
  const sep = 4;
  const headerH = 12; // 顶部颜色图例条
  const totalW = panelW * 3 + sep * 2;
  const totalH = panelH + headerH;

  // 孔洞提示掩码
  const holeMask = new Uint8Array(srcW * srcH);
  for (const h of holes || []) {
    for (const pix of h.pixels) holeMask[pix] = 1;
  }

  // 重复刻掩码（如果有）
  const dupMask = duplicateSegments && duplicateSegments.length > 0
    ? rasterizeSegmentsToMask(duplicateSegments, grid).mask
    : null;

  // 轮廓模式下把单像素线条微膨 1px 以便肉眼清晰可见（仅影响图片显示，不影响指标）
  const visExp = compareKind === "outline" ? dilateMaskByMm(expectedMask, grid, grid.pixelMm * 1.1) : expectedMask;
  const visAct = compareKind === "outline" ? dilateMaskByMm(actualMask, grid, grid.pixelMm * 1.1) : actualMask;

  const rgba = new Uint8Array(totalW * totalH * 4);
  // 白色背景
  for (let i = 0; i < totalW * totalH; i += 1) {
    rgba[i * 4] = 255;
    rgba[i * 4 + 1] = 255;
    rgba[i * 4 + 2] = 255;
    rgba[i * 4 + 3] = 255;
  }

  // 顶部图例色条（左栏深灰=应刻，中栏炭黑=实刻，右栏分四段：绿命中/蓝漏刻/红多刻/橙重复）
  for (let y = 0; y < headerH; y += 1) {
    for (let x = 0; x < panelW; x += 1) setPixel(rgba, totalW, x, y, 51, 65, 85);
    for (let x = 0; x < panelW; x += 1) setPixel(rgba, totalW, panelW + sep + x, y, 30, 41, 59);
    const rx0 = (panelW + sep) * 2;
    const q = Math.max(1, Math.floor(panelW / 4));
    for (let x = 0; x < panelW; x += 1) {
      if (x < q) setPixel(rgba, totalW, rx0 + x, y, 22, 163, 74); // 绿：命中
      else if (x < q * 2) setPixel(rgba, totalW, rx0 + x, y, 37, 99, 235); // 蓝：漏刻
      else if (x < q * 3) setPixel(rgba, totalW, rx0 + x, y, 220, 38, 38); // 红：多刻
      else setPixel(rgba, totalW, rx0 + x, y, 245, 158, 11); // 橙：重复刻
    }
  }

  // 分隔线
  for (let y = 0; y < totalH; y += 1) {
    for (let s = 0; s < sep; s += 1) {
      setPixel(rgba, totalW, panelW + s, y, 203, 213, 225);
      setPixel(rgba, totalW, panelW * 2 + sep + s, y, 203, 213, 225);
    }
  }

  const p2x = panelW + sep;
  const p3x = (panelW + sep) * 2;

  for (let py = 0; py < panelH; py += 1) {
    const sy0 = py * scale;
    const sy1 = Math.min(srcH, sy0 + scale);
    const outY = headerH + py;
    for (let px = 0; px < panelW; px += 1) {
      const sx0 = px * scale;
      const sx1 = Math.min(srcW, sx0 + scale);
      let hasExp = false;
      let hasAct = false;
      let hasHole = false;
      let hasDup = false;
      let hasMiss = false;
      let hasExtra = false;
      let hasMatch = false;

      for (let sy = sy0; sy < sy1; sy += 1) {
        const off = sy * srcW;
        for (let sx = sx0; sx < sx1; sx += 1) {
          const idx = off + sx;
          const e = visExp[idx] === 1;
          const a = visAct[idx] === 1;
          if (e) hasExp = true;
          if (a) hasAct = true;
          if (holeMask[idx]) hasHole = true;
          if (dupMask && dupMask[idx]) hasDup = true;

          if (compareKind === "outline") {
            if (e && distToActualPx[idx] <= matchTolPx) hasMatch = true;
            else if (e) hasMiss = true;
            if (a && distToExpectedPx[idx] > matchTolPx) hasExtra = true;
          } else {
            if (e && a) hasMatch = true;
            else if (e && !a) hasMiss = true;
            else if (!e && a) hasExtra = true;
          }
        }
      }

      // 左栏：应刻参考
      if (hasExp) setPixel(rgba, totalW, px, outY, 15, 23, 42);
      else if (hasHole) setPixel(rgba, totalW, px, outY, 224, 242, 254);

      // 中栏：实刻刀路
      if (hasAct) setPixel(rgba, totalW, p2x + px, outY, 30, 41, 59);

      // 右栏：分色差异（优先级：重复橙 > 多刻红 > 漏刻蓝 > 命中绿）
      if (hasDup) setPixel(rgba, totalW, p3x + px, outY, 245, 158, 11);
      else if (hasExtra) setPixel(rgba, totalW, p3x + px, outY, 220, 38, 38);
      else if (hasMiss) setPixel(rgba, totalW, p3x + px, outY, 37, 99, 235);
      else if (hasMatch) setPixel(rgba, totalW, p3x + px, outY, 22, 163, 74);
      else if (hasHole) setPixel(rgba, totalW, p3x + px, outY, 240, 249, 255);
    }
  }

  return encodeRgbaPng(rgba, totalW, totalH);
}
