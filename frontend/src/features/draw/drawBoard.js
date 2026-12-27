import { drawSizeValue } from "../../shared/engrave/drawConnection.js";
import { isDrawReferenceElement } from "../../shared/engrave/drawReference.js";
import { SVG_CANVAS_PX_PER_MM, isVectorImageElement } from "../../shared/engrave/svgImport.js";
import { DRAW_BOARD_KEY } from "../../shared/lib/storageKeys.js";
import { computeDrawElementsBounds, isLaserCanvasElement } from "./drawLayers.js";

export { DRAW_BOARD_KEY };

export const DEFAULT_BOARD_WIDTH_MM = 100;
export const DEFAULT_BOARD_HEIGHT_MM = 80;
export const MIN_BOARD_MM = 1;
export const MIN_DRAG_BOARD_MM = 10;
export const MAX_BOARD_MM = 2000;
export const BOARD_OVERFLOW_MESSAGE = "图案有一部分在板子外面";

const DEFAULT_WORK_AREA_MM = 100;

export function defaultDrawBoard() {
  return {
    widthMm: DEFAULT_BOARD_WIDTH_MM,
    heightMm: DEFAULT_BOARD_HEIGHT_MM,
    cx: null,
    cy: null,
    locked: false,
  };
}

export function roundBoardMm(value) {
  const num = Number(value);
  if (!Number.isFinite(num)) return 0;
  return Math.round(num * 10) / 10;
}

export function formatBoardMm(value) {
  const rounded = roundBoardMm(value);
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(1).replace(/\.0$/, "");
}

/** 校验用户输入的材料板宽 / 高（mm）：须大于 0 且不超过合理上限。 */
export function validateBoardDimensionMm(raw, label = "尺寸") {
  const text = String(raw ?? "").trim();
  if (!text) {
    return { valid: false, empty: true, value: null, error: "" };
  }
  const num = Number(text);
  if (!Number.isFinite(num) || num <= 0) {
    return { valid: false, empty: false, value: null, error: `${label}须大于 0` };
  }
  if (num < MIN_BOARD_MM) {
    return { valid: false, empty: false, value: null, error: `${label}至少 ${MIN_BOARD_MM} mm` };
  }
  if (num > MAX_BOARD_MM) {
    return { valid: false, empty: false, value: null, error: `${label}不能超过 ${MAX_BOARD_MM} mm` };
  }
  return { valid: true, empty: false, value: roundBoardMm(num), error: "" };
}

/** 序列化材料板状态供 localStorage 保存（仅本机偏好，不进画布场景也不发后端）。 */
export function serializeDrawBoard(board) {
  if (!board || typeof board !== "object") return "";
  const w = validateBoardDimensionMm(board.widthMm);
  const h = validateBoardDimensionMm(board.heightMm);
  if (!w.valid || !h.valid) return "";
  const cx = Number.isFinite(board.cx) ? Math.round(board.cx * 100) / 100 : null;
  const cy = Number.isFinite(board.cy) ? Math.round(board.cy * 100) / 100 : null;
  return JSON.stringify({
    version: 1,
    widthMm: w.value,
    heightMm: h.value,
    cx,
    cy,
    locked: Boolean(board.locked),
  });
}

/** 解析本机保存的材料板状态；空或任何损坏字段均返回 null，由调用方回退默认值。 */
export function parseDrawBoard(raw) {
  if (typeof raw !== "string" || !raw) return null;
  try {
    const data = JSON.parse(raw);
    if (!data || typeof data !== "object" || Array.isArray(data) || data.version !== 1) return null;
    const w = validateBoardDimensionMm(data.widthMm);
    const h = validateBoardDimensionMm(data.heightMm);
    if (!w.valid || !h.valid) return null;
    const hasCx = data.cx !== null && data.cx !== undefined;
    const hasCy = data.cy !== null && data.cy !== undefined;
    if (hasCx !== hasCy) return null;
    let cx = null;
    let cy = null;
    if (hasCx) {
      if (typeof data.cx !== "number" || typeof data.cy !== "number") return null;
      if (!Number.isFinite(data.cx) || !Number.isFinite(data.cy)) return null;
      cx = data.cx;
      cy = data.cy;
    }
    if (typeof data.locked !== "boolean") return null;
    return {
      widthMm: w.value,
      heightMm: h.value,
      cx,
      cy,
      locked: data.locked,
    };
  } catch {
    return null;
  }
}

export function readDrawBoard(storage) {
  try {
    const raw = storage?.getItem?.(DRAW_BOARD_KEY) ?? null;
    const parsed = parseDrawBoard(raw);
    return parsed
      ? { ...parsed, saved: true }
      : { ...defaultDrawBoard(), saved: false };
  } catch {
    return { ...defaultDrawBoard(), saved: false };
  }
}

export function writeDrawBoard(storage, board) {
  try {
    if (!storage) return false;
    const serialized = serializeDrawBoard(board);
    if (!serialized) return false;
    storage.setItem(DRAW_BOARD_KEY, serialized);
    return true;
  } catch {
    return false;
  }
}

/** 选出参与板子比例换算与越界判断的图案元素：排除已删除元素和所有参考底图（含临时底图）。 */
export function selectBoardPatternElements(elements, { hasAssignedLayers = false, assignedElements = null } = {}) {
  if (hasAssignedLayers && Array.isArray(assignedElements) && assignedElements.length > 0) {
    return assignedElements.filter((el) => isLaserCanvasElement(el));
  }
  return (Array.isArray(elements) ? elements : []).filter(
    (el) => Boolean(el && !el.isDeleted && !isDrawReferenceElement(el)),
  );
}

/** 读取画布里首个导入 SVG / DXF 的画布单位比例（mm / canvasUnit），与后端 `sketch.rs::imported_unit_mm` 一致。 */
function importedVectorUnitMm(elements) {
  for (const el of Array.isArray(elements) ? elements : []) {
    if (!el || el.isDeleted || !isVectorImageElement(el)) continue;
    const raw = el.customData?.moss_vector?.canvas_mm_per_unit;
    if (raw === null || raw === undefined) return 1 / SVG_CANVAS_PX_PER_MM;
    const unit = Number(raw);
    if (Number.isFinite(unit) && unit > 0 && unit <= 100) return unit;
  }
  return null;
}

/** 与后端 `crates/laser-api/src/generation/mod.rs::auto_fit_margin_mm` 一致：每边留行程的 2%，至少 2 mm。 */
function autoFitMarginMm(axisMm) {
  return Math.max(axisMm * 0.02, 2);
}

/** 与后端一致的幅面自动等比缩小：能放下保持原大，放不下留边距缩小。 */
function autoFitToWorkArea(widthMm, heightMm, areaW, areaH) {
  if (widthMm <= areaW + 1e-9 && heightMm <= areaH + 1e-9) {
    return { widthMm, heightMm, autoFitted: false };
  }
  const fitW = Math.max(areaW - 2 * autoFitMarginMm(areaW), areaW * 0.5);
  const fitH = Math.max(areaH - 2 * autoFitMarginMm(areaH), areaH * 0.5);
  const scale = Math.min(fitW / widthMm, fitH / heightMm);
  return {
    widthMm: widthMm * scale,
    heightMm: heightMm * scale,
    autoFitted: true,
  };
}

function normalizeWorkArea(value) {
  const num = Number(value);
  return Number.isFinite(num) && num > 0 ? num : DEFAULT_WORK_AREA_MM;
}

/**
 * 计算材料板与画布的换算比例 `pxPerMm`（每 1 真实毫米对应多少 Excalidraw 场景单位）。
 * 关键不变量：屏幕上 `图案宽 : 板子宽 === 成品宽 : 材料宽`（按生效轴一致），保证板子按真实毫米缩放。
 *
 * 优先级：
 * 1. 空画布：按 MOSS 画布约定 `SVG_CANVAS_PX_PER_MM`（4 单位/mm）；
 * 2. 未过期预览（含旧算法生成的未过期预览）：以预览的 `actual_width_mm / actual_height_mm` 为准；
 * 3. 用户手填成品宽 / 高：按锁定比例换算（只填宽、只填高、宽高都填取紧约束）；
 * 4. 宽高留空：统一按画板原比例（导入图取 `canvas_mm_per_unit`，其余固定 `0.25 mm/单位`），超出机器行程按后端余量规则自动缩小。
 */
export function resolveDrawBoardScale({
  elements = [],
  hasAssignedLayers = false,
  assignedElements = null,
  form = null,
  maxWidthMm = DEFAULT_WORK_AREA_MM,
  maxHeightMm = DEFAULT_WORK_AREA_MM,
  previewSize = null,
} = {}) {
  const patternElements = selectBoardPatternElements(elements, { hasAssignedLayers, assignedElements });
  const patternBounds = computeDrawElementsBounds(patternElements);
  if (!patternBounds) {
    return {
      pxPerMm: SVG_CANVAS_PX_PER_MM,
      patternBounds: null,
      patternSizeMm: null,
      source: "empty",
      autoFitted: false,
    };
  }

  const sceneW = patternBounds.width;
  const sceneH = patternBounds.height;
  const formW = drawSizeValue(form?.width_mm);
  const formH = drawSizeValue(form?.height_mm);
  const areaW = normalizeWorkArea(maxWidthMm);
  const areaH = normalizeWorkArea(maxHeightMm);

  const previewUnitMm = Number(previewSize?.canvasMmPerUnit);
  if (Number.isFinite(previewUnitMm) && previewUnitMm > 0) {
    const pxPerMm = 1 / previewUnitMm;
    if (Number.isFinite(pxPerMm) && pxPerMm > 0) {
      return {
        pxPerMm,
        patternBounds,
        patternSizeMm: { widthMm: sceneW * previewUnitMm, heightMm: sceneH * previewUnitMm },
        source: "preview",
        autoFitted: Boolean(previewSize?.autoFitted),
      };
    }
  }

  const previewW = Number(previewSize?.widthMm);
  const previewH = Number(previewSize?.heightMm);
  const hasPreview = Number.isFinite(previewW) && previewW > 0 && Number.isFinite(previewH) && previewH > 0;

  if (hasPreview) {
    let pxPerMm;
    if (formW && !formH) {
      pxPerMm = sceneW / previewW;
    } else if (!formW && formH) {
      pxPerMm = sceneH / previewH;
    } else if (formW && formH) {
      pxPerMm = formW / sceneW <= formH / sceneH ? sceneW / previewW : sceneH / previewH;
    } else {
      pxPerMm = sceneW >= sceneH ? sceneW / previewW : sceneH / previewH;
    }
    if (Number.isFinite(pxPerMm) && pxPerMm > 0) {
      return {
        pxPerMm,
        patternBounds,
        patternSizeMm: { widthMm: previewW, heightMm: previewH },
        source: "preview",
        autoFitted: Boolean(previewSize?.autoFitted),
      };
    }
  }

  if (formW || formH) {
    let mmPerUnit;
    if (formW && formH) {
      mmPerUnit = Math.min(formW / sceneW, formH / sceneH);
    } else if (formW) {
      mmPerUnit = formW / sceneW;
    } else {
      mmPerUnit = formH / sceneH;
    }
    const pxPerMm = 1 / mmPerUnit;
    if (Number.isFinite(pxPerMm) && pxPerMm > 0) {
      return {
        pxPerMm,
        patternBounds,
        patternSizeMm: { widthMm: sceneW * mmPerUnit, heightMm: sceneH * mmPerUnit },
        source: "form",
        autoFitted: false,
      };
    }
  }

  const unitMm = importedVectorUnitMm(patternElements) ?? (1 / SVG_CANVAS_PX_PER_MM);
  const nativeW = sceneW * unitMm;
  const nativeH = sceneH * unitMm;
  const fitted = autoFitToWorkArea(nativeW, nativeH, areaW, areaH);
  const pxPerMm = sceneW >= sceneH ? sceneW / fitted.widthMm : sceneH / fitted.heightMm;
  return {
    pxPerMm: Number.isFinite(pxPerMm) && pxPerMm > 0 ? pxPerMm : SVG_CANVAS_PX_PER_MM,
    patternBounds,
    patternSizeMm: { widthMm: fitted.widthMm, heightMm: fitted.heightMm },
    source: "canvas",
    autoFitted: fitted.autoFitted,
  };
}

/** 材料板在 Excalidraw 场景坐标系下的外框 `{ x, y, width, height, cx, cy }`。 */
export function boardSceneRect(board, pxPerMm) {
  if (!board || !Number.isFinite(board.cx) || !Number.isFinite(board.cy)) return null;
  if (!Number.isFinite(pxPerMm) || pxPerMm <= 0) return null;
  const width = board.widthMm * pxPerMm;
  const height = board.heightMm * pxPerMm;
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) return null;
  return {
    x: board.cx - width / 2,
    y: board.cy - height / 2,
    width,
    height,
    cx: board.cx,
    cy: board.cy,
  };
}

/** 将场景坐标的板子矩形换算为 `.m-draw-stage` 内的屏幕像素位置与尺寸（与 Excalidraw 渲染公式一致）。 */
export function boardScreenRect(sceneRect, view) {
  if (!sceneRect || !view) return null;
  const zoom = Number(view.zoom);
  const scrollX = Number(view.scrollX);
  const scrollY = Number(view.scrollY);
  if (!Number.isFinite(zoom) || zoom <= 0 || !Number.isFinite(scrollX) || !Number.isFinite(scrollY)) return null;
  return {
    left: (sceneRect.x + scrollX) * zoom,
    top: (sceneRect.y + scrollY) * zoom,
    width: sceneRect.width * zoom,
    height: sceneRect.height * zoom,
  };
}

/**
 * 计算板子外沿标签条在 `.m-draw-stage` 内的最终屏幕位置：
 * - 板子完全离开画面时隐藏；
 * - 平时贴在板子左上外沿，放不下时自动夹到可见安全区 `[padX, stageW - padX] × [safeTop, safeBottom]`，
 *   避免被顶部工具条、状态条、底部撤销/缩放条或左右边缘遮挡。
 */
export function computeBoardBarLayout({
  boardScreen,
  stageWidth,
  stageHeight,
  barWidth,
  barHeight,
  safeTop = 8,
  safeBottom = stageHeight - 8,
  padX = 8,
  gap = 6,
}) {
  if (!boardScreen) return { visible: false, left: 0, top: 0 };
  const sw = Number(stageWidth);
  const sh = Number(stageHeight);
  if (!Number.isFinite(sw) || sw <= 0 || !Number.isFinite(sh) || sh <= 0) {
    return { visible: false, left: 0, top: 0 };
  }
  const offScreen =
    boardScreen.left + boardScreen.width <= 0
    || boardScreen.left >= sw
    || boardScreen.top + boardScreen.height <= 0
    || boardScreen.top >= sh;
  if (offScreen) {
    return { visible: false, left: 0, top: 0 };
  }
  const bw = Math.max(0, Number(barWidth) || 0);
  const bh = Math.max(0, Number(barHeight) || 0);
  const minLeft = Math.max(0, Number(padX) || 0);
  const maxLeft = Math.max(minLeft, sw - minLeft - bw);
  const minTop = Math.max(0, Number(safeTop) || 0);
  const maxTop = Math.max(minTop, Math.min(sh, Number(safeBottom) || sh) - bh);
  const idealLeft = boardScreen.left;
  const idealTop = boardScreen.top - bh - gap;
  // 矮横屏等上方放不下标签但左右宽裕时，顺延贴在板子右侧（优先，让出左侧拇指平移区）或左侧外沿，不盖住板子中央。
  if (idealTop < minTop) {
    const sideTop = Math.min(maxTop, Math.max(minTop, boardScreen.top));
    const rightSide = boardScreen.left + boardScreen.width + gap;
    if (rightSide <= sw - minLeft - bw) {
      return { visible: true, left: rightSide, top: sideTop };
    }
    const leftSide = boardScreen.left - bw - gap;
    if (leftSide >= minLeft) {
      return { visible: true, left: leftSide, top: sideTop };
    }
  }
  return {
    visible: true,
    left: Math.min(maxLeft, Math.max(minLeft, idealLeft)),
    top: Math.min(maxTop, Math.max(minTop, idealTop)),
  };
}

/** 判断图案是否有一部分超出材料板；保留 0.1 mm / 0.5 场景单位容差避免浮点抖动误报。 */
export function isPatternOutsideBoard(patternBounds, sceneRect, pxPerMm = SVG_CANVAS_PX_PER_MM) {
  if (!patternBounds || !sceneRect) return false;
  const eps = Math.max(0.5, (Number.isFinite(pxPerMm) && pxPerMm > 0 ? pxPerMm : SVG_CANVAS_PX_PER_MM) * 0.1);
  return (
    patternBounds.x < sceneRect.x - eps
    || patternBounds.y < sceneRect.y - eps
    || patternBounds.x + patternBounds.width > sceneRect.x + sceneRect.width + eps
    || patternBounds.y + patternBounds.height > sceneRect.y + sceneRect.height + eps
  );
}

/** 没有保存过位置时的初始中心：已有图案对齐图案中心，空画布对齐画布视口中心。 */
export function computeInitialBoardCenter({ patternBounds = null, appState = null } = {}) {
  if (patternBounds) {
    return {
      cx: patternBounds.x + patternBounds.width / 2,
      cy: patternBounds.y + patternBounds.height / 2,
    };
  }
  const width = Number(appState?.width);
  const height = Number(appState?.height);
  const zoom = Number(appState?.zoom?.value ?? 1);
  const scrollX = Number(appState?.scrollX ?? 0);
  const scrollY = Number(appState?.scrollY ?? 0);
  if (Number.isFinite(width) && width > 0 && Number.isFinite(height) && height > 0 && Number.isFinite(zoom) && zoom > 0) {
    return {
      cx: width / (2 * zoom) - scrollX,
      cy: height / (2 * zoom) - scrollY,
    };
  }
  return null;
}

/** 拖右下角把手改大小：固定左上角不动，宽高夹紧在 `[MIN_DRAG_BOARD_MM, MAX_BOARD_MM]` 并按 1 mm 取整。 */
export function resizeBoardFromCorner({
  startWidthMm,
  startHeightMm,
  startLeftScene,
  startTopScene,
  dxScene,
  dyScene,
  pxPerMm,
}) {
  const safeScale = Number.isFinite(pxPerMm) && pxPerMm > 0 ? pxPerMm : SVG_CANVAS_PX_PER_MM;
  const clamp = (val) => Math.min(MAX_BOARD_MM, Math.max(MIN_DRAG_BOARD_MM, Math.round(val)));
  const widthMm = clamp(startWidthMm + dxScene / safeScale);
  const heightMm = clamp(startHeightMm + dyScene / safeScale);
  return {
    widthMm,
    heightMm,
    cx: startLeftScene + (widthMm * safeScale) / 2,
    cy: startTopScene + (heightMm * safeScale) / 2,
  };
}

/** 方向键微调板子位置（单位：mm，转换为场景单位平移）。 */
export function nudgeBoardPosition(board, dxMm, dyMm, pxPerMm) {
  if (!board || board.locked || !Number.isFinite(board.cx) || !Number.isFinite(board.cy)) return board;
  const safeScale = Number.isFinite(pxPerMm) && pxPerMm > 0 ? pxPerMm : SVG_CANVAS_PX_PER_MM;
  return {
    ...board,
    cx: board.cx + dxMm * safeScale,
    cy: board.cy + dyMm * safeScale,
  };
}

/** 方向键微调板子尺寸（单位：mm，固定左上角不动）。 */
export function nudgeBoardSize(board, dWidthMm, dHeightMm, pxPerMm) {
  if (!board || board.locked) return board;
  const safeScale = Number.isFinite(pxPerMm) && pxPerMm > 0 ? pxPerMm : SVG_CANVAS_PX_PER_MM;
  const clamp = (val) => Math.min(MAX_BOARD_MM, Math.max(MIN_BOARD_MM, roundBoardMm(val)));
  const nextW = clamp(board.widthMm + dWidthMm);
  const nextH = clamp(board.heightMm + dHeightMm);
  if (!Number.isFinite(board.cx) || !Number.isFinite(board.cy)) {
    return { ...board, widthMm: nextW, heightMm: nextH };
  }
  const left = board.cx - (board.widthMm * safeScale) / 2;
  const top = board.cy - (board.heightMm * safeScale) / 2;
  return {
    ...board,
    widthMm: nextW,
    heightMm: nextH,
    cx: left + (nextW * safeScale) / 2,
    cy: top + (nextH * safeScale) / 2,
  };
}
