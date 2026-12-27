function parseFrameBox(frame) {
  if (!frame || typeof frame !== "object") return null;
  const minX = Number(frame.min_x);
  const maxX = Number(frame.max_x);
  const minY = Number(frame.min_y);
  const maxY = Number(frame.max_y);
  if (![minX, maxX, minY, maxY].every(Number.isFinite)) return null;
  if (!(maxX > minX && maxY > minY)) return null;
  return { minX, maxX, minY, maxY };
}

function parseHullBox(hull, fallbackFrame = null) {
  if (!Array.isArray(hull) || hull.length < 2) return null;
  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  let validCount = 0;
  for (const pt of hull) {
    const x = Array.isArray(pt) ? Number(pt[0]) : Number(pt?.x);
    const y = Array.isArray(pt) ? Number(pt[1]) : Number(pt?.y);
    if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
    validCount += 1;
  }
  if (validCount < 2) return null;
  if (!(maxX > minX)) {
    if (fallbackFrame && fallbackFrame.maxX > fallbackFrame.minX) {
      minX = fallbackFrame.minX;
      maxX = fallbackFrame.maxX;
    } else {
      return null;
    }
  }
  if (!(maxY > minY)) {
    if (fallbackFrame && fallbackFrame.maxY > fallbackFrame.minY) {
      minY = fallbackFrame.minY;
      maxY = fallbackFrame.maxY;
    } else {
      return null;
    }
  }
  return { minX, maxX, minY, maxY };
}

function unionBoxes(...boxes) {
  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  for (const b of boxes) {
    if (!b) continue;
    if (b.minX < minX) minX = b.minX;
    if (b.maxX > maxX) maxX = b.maxX;
    if (b.minY < minY) minY = b.minY;
    if (b.maxY > maxY) maxY = b.maxY;
  }
  if (!Number.isFinite(minX)) return null;
  return { minX, maxX, minY, maxY };
}

function inferTransparentPreview(workflow) {
  const src = String(workflow?.source_type || "").toLowerCase();
  const artifacts = workflow?.artifacts || {};
  if (src === "image") {
    return artifacts.engraving_mode === "outline";
  }
  if (src === "text" && artifacts.engrave_route === "image") {
    return false;
  }
  return true;
}

function resolveFullPatternBox(frameBox, hullBox, safeArtW, safeArtH, hasRealArt, artifacts) {
  if (frameBox) {
    const overscan = Number(artifacts.scan_options?.overscan_mm);
    const frameW = frameBox.maxX - frameBox.minX;
    const hasOverscanInFrame =
      Number.isFinite(overscan)
      && overscan > 0
      && hasRealArt
      && Math.abs(frameW - (safeArtW + 2 * overscan)) <= Math.max(0.25, overscan * 0.15)
      && frameW > 2 * overscan + 0.05;
    return hasOverscanInFrame
      ? {
          minX: frameBox.minX + overscan,
          maxX: frameBox.maxX - overscan,
          minY: frameBox.minY,
          maxY: frameBox.maxY,
        }
      : frameBox;
  }
  if (hullBox) return hullBox;
  return {
    minX: -safeArtW / 2,
    maxX: safeArtW / 2,
    minY: -safeArtH / 2,
    maxY: safeArtH / 2,
  };
}

/**
 * 统一毫米坐标系换算（激光头起点为 (0, 0)，X 向右、Y 向上）：
 * - 木板、图案、红十字全部从同一套毫米框线性映射到木板 CSS 百分比；
 * - 透明图（裁切至墨迹边界）严格对到 `frame_hull_mm` 外接框（缺 hull 时退回 `frame_mm`）；
 * - 不透明图（照片涂满 / 文字转图片）对到真实图案幅面：当 `frame_mm` 含左右过扫描
 *   （`frameW ≈ width_mm + 2 * overscan_mm`，即左下角光栅起刻）时扣除左右过扫描；
 * - 红十字永远是 `(0, 0)`；缺 `frame_mm` 与 `frame_hull_mm` 时不画红十字，绝不猜测。
 */
export function computeSlabLayout({
  workflow = null,
  dimensions = null,
  origin = "center",
  isTransparent = undefined,
} = {}) {
  const artifacts = workflow?.artifacts || {};
  const artW = Number(dimensions?.width ?? artifacts.width_mm);
  const artH = Number(dimensions?.height ?? artifacts.height_mm);
  const hasRealArt = Number.isFinite(artW) && artW > 0 && Number.isFinite(artH) && artH > 0;
  const safeArtW = hasRealArt ? artW : 40;
  const safeArtH = hasRealArt ? artH : 16;

  const frameBox = parseFrameBox(artifacts.frame_mm);
  const hullBox = parseHullBox(artifacts.frame_hull_mm, frameBox);
  const hasOriginCoords = Boolean(frameBox || hullBox);
  const transparent = typeof isTransparent === "boolean" ? isTransparent : inferTransparentPreview(workflow);
  const fullPatternBox = resolveFullPatternBox(frameBox, hullBox, safeArtW, safeArtH, hasRealArt, artifacts);

  let artBox;
  if (hasOriginCoords) {
    artBox = transparent ? hullBox || frameBox : fullPatternBox;
  } else {
    artBox = fullPatternBox;
  }

  const rawBoardW = Number(artifacts.board_width_mm);
  const rawBoardH = Number(artifacts.board_height_mm);
  const hasBoard = Number.isFinite(rawBoardW) && rawBoardW > 0 && Number.isFinite(rawBoardH) && rawBoardH > 0;
  const effectiveOrigin = artifacts.origin || origin;
  const isGcodeSource = origin === "file_defined" || workflow?.source_type === "gcode";

  let boardBox;
  if (hasBoard) {
    let nominalBoard;
    if (!hasOriginCoords || isGcodeSource) {
      const refBox = unionBoxes(artBox, frameBox) || artBox;
      const cx = (refBox.minX + refBox.maxX) / 2;
      const cy = (refBox.minY + refBox.maxY) / 2;
      nominalBoard = {
        minX: cx - rawBoardW / 2,
        maxX: cx + rawBoardW / 2,
        minY: cy - rawBoardH / 2,
        maxY: cy + rawBoardH / 2,
      };
    } else if (effectiveOrigin === "lower_left") {
      nominalBoard = { minX: 0, maxX: rawBoardW, minY: 0, maxY: rawBoardH };
    } else {
      nominalBoard = {
        minX: -rawBoardW / 2,
        maxX: rawBoardW / 2,
        minY: -rawBoardH / 2,
        maxY: rawBoardH / 2,
      };
    }
    boardBox = unionBoxes(nominalBoard, artBox, frameBox);
  } else {
    const contentUnion = unionBoxes(
      artBox,
      frameBox,
      hasOriginCoords && !isGcodeSource ? { minX: 0, maxX: 0, minY: 0, maxY: 0 } : null,
    );
    const contentW = Math.max(1, contentUnion.maxX - contentUnion.minX);
    const contentH = Math.max(1, contentUnion.maxY - contentUnion.minY);
    const padX = Math.max(8, contentW * 0.18);
    const padY = Math.max(7, contentH * 0.28);
    let minX = contentUnion.minX - padX;
    let maxX = contentUnion.maxX + padX;
    let minY = contentUnion.minY - padY;
    let maxY = contentUnion.maxY + padY;

    if (maxX - minX < 58) {
      const extra = (58 - (maxX - minX)) / 2;
      minX -= extra;
      maxX += extra;
    }
    if (maxY - minY < 36) {
      const extra = (36 - (maxY - minY)) / 2;
      minY -= extra;
      maxY += extra;
    }

    // 防止极扁/极瘦的文字把木板拉成细条：对称扩宽/扩高，所有毫米坐标零位移
    const curW = maxX - minX;
    const curH = maxY - minY;
    const ratio = curW / curH;
    if (ratio > 1.85) {
      const extraH = (curW / 1.85 - curH) / 2;
      minY -= extraH;
      maxY += extraH;
    } else if (ratio < 0.72) {
      const extraW = (curH * 0.72 - curW) / 2;
      minX -= extraW;
      maxX += extraW;
    }
    boardBox = { minX, maxX, minY, maxY };
  }

  const boardW = boardBox.maxX - boardBox.minX;
  const boardH = boardBox.maxY - boardBox.minY;
  const toXPct = (x) => ((x - boardBox.minX) / boardW) * 100;
  const toYPct = (y) => ((boardBox.maxY - y) / boardH) * 100;

  const leftPct = toXPct(artBox.minX);
  const topPct = toYPct(artBox.maxY);
  const artWidthPct = ((artBox.maxX - artBox.minX) / boardW) * 100;
  const artHeightPct = ((artBox.maxY - artBox.minY) / boardH) * 100;

  // 照片对比容器坐标：光栅模式与 artBox 重合；线稿模式按完整照片幅面对齐，并给出刻痕相对偏移
  const fullBox = unionBoxes(fullPatternBox, artBox) || artBox;
  const fullW = Math.max(1e-6, fullBox.maxX - fullBox.minX);
  const fullH = Math.max(1e-6, fullBox.maxY - fullBox.minY);
  const compareBox = {
    leftPct: Math.round(toXPct(fullBox.minX) * 100) / 100,
    topPct: Math.round(toYPct(fullBox.maxY) * 100) / 100,
    widthPct: Math.round((fullW / boardW) * 10000) / 100,
    heightPct: Math.round((fullH / boardH) * 10000) / 100,
    burnLeftPct: Math.round(((artBox.minX - fullBox.minX) / fullW) * 10000) / 100,
    burnTopPct: Math.round(((fullBox.maxY - artBox.maxY) / fullH) * 10000) / 100,
    burnWidthPct: Math.round(((artBox.maxX - artBox.minX) / fullW) * 10000) / 100,
    burnHeightPct: Math.round(((artBox.maxY - artBox.minY) / fullH) * 10000) / 100,
  };

  let showOriginCrosshair = false;
  let originXPct = 50;
  let originYPct = 50;
  if (hasOriginCoords) {
    const cx = toXPct(0);
    const cy = toYPct(0);
    if (cx >= -0.01 && cx <= 100.01 && cy >= -0.01 && cy <= 100.01) {
      originXPct = Math.min(100, Math.max(0, cx));
      originYPct = Math.min(100, Math.max(0, cy));
      showOriginCrosshair = true;
    }
  }

  return {
    boardW: Math.round(boardW * 10) / 10,
    boardH: Math.round(boardH * 10) / 10,
    artW: Math.round((artBox.maxX - artBox.minX) * 10) / 10,
    artH: Math.round((artBox.maxY - artBox.minY) * 10) / 10,
    artWidthPct: Math.round(artWidthPct * 100) / 100,
    artHeightPct: Math.round(artHeightPct * 100) / 100,
    leftPct: Math.round(leftPct * 100) / 100,
    topPct: Math.round(topPct * 100) / 100,
    compareBox,
    originXPct: Math.round(originXPct * 100) / 100,
    originYPct: Math.round(originYPct * 100) / 100,
    showOriginCrosshair,
    hasRealArt,
  };
}
