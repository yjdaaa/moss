/**
 * AI 中心「拍照读卡」（融合技术书 r108 第 3 步 / r111）前端纯逻辑：
 * - 服务端标定摘要列表规整与选项标签格式化；
 * - 触屏拍照属性判断；
 * - 读卡错误码 → 原因与重拍建议；
 * - 摆正图推荐格坐标换算（与 `laser_core::card_reader` 同公式）；
 * - 5×5 深浅矩阵构造、后端 `met_target` 读取与人工改选；
 * - 确认保存（雕刻 `select-cell` → 照片 `set_material_params`）请求体与结果摘要构造。
 * 保持零 React 依赖，供组件与单元测试共用。
 */

import { formatLinkHistoryTime } from "../../shared/device/linkCheck.js";
import { isSurfaceKey, powerScaleToPercent } from "./materialLabState.js";
import { detectClientOs } from "../../shared/lib/platform.js";

/** 拉取最近综合测试卡摘要列表的默认查询路径。 */
export const CARD_CALIBRATIONS_LIST_URL = "/api/material-lab/calibrations?test_type=card&limit=10";

/** 与后端 `laser_core::card_reader` 一致的摆正图分辨率常数。 */
export const DEFAULT_RECTIFIED_PX_PER_MM = 10;
export const MAX_RECTIFIED_EDGE_PX = 1600;
export const MIN_RECTIFIED_PX_PER_MM = 4;
export const MAX_UPLOAD_PHOTO_BYTES = 20 * 1024 * 1024;

/** 后端 `/api/material-lab/read-card` 全部错误码对应的中文说明与重拍建议。 */
export const CARD_READ_ERROR_GUIDES = Object.freeze({
  calibration_missing: {
    title: "找不到这张测试卡记录",
    reason: "服务端没有找到对应的标定记录，可能已被清理或换了运行目录。",
    advice: "请先去材料实验室重新生成并烧制一张综合测试卡。",
  },
  not_a_test_card: {
    title: "这条记录不是综合测试卡",
    reason: "选中的标定记录不是综合测试卡（缺少定位标记与灰阶条）。",
    advice: "请在材料实验室选择「综合测试卡」重新生成后再拍照读卡。",
  },
  card_layout_invalid: {
    title: "测试卡排版数据缺失",
    reason: "这条标定记录的布局信息不完整，无法对齐格子位置。",
    advice: "请回材料实验室重新生成一张综合测试卡。",
  },
  invalid_image_path: {
    title: "照片路径无效",
    reason: "上传后的照片路径异常，服务端拒绝读取。",
    advice: "请重新点「选照片」再传一次。",
  },
  image_not_found: {
    title: "找不到上传的照片",
    reason: "上传目录里没有找到刚才的照片文件。",
    advice: "请重新选择照片上传。",
  },
  image_read_failed: {
    title: "读取照片失败",
    reason: "服务端读取上传的照片时出错。",
    advice: "请确认照片文件未损坏，再重新选择上传。",
  },
  card_image_unsupported: {
    title: "照片格式不支持或文件过大",
    reason: "只支持 JPG 或 PNG 照片（苹果手机 HEIC/HEIF 暂不支持，且不超过 20 MB）。",
    advice: "请把照片存成 JPG 或 PNG，必要时压缩尺寸后再上传。",
  },
  card_fiducials_not_found: {
    title: "没认出四角定位标记",
    reason: "照片里找不到完整的四个 4 mm 黑色定位方块。",
    advice: "请从正上方拍，让整张测试卡完整进画面、四周露出底板，并确认四角黑块烧清无遮挡。",
  },
  card_orientation_unknown: {
    title: "没认出方向标记",
    reason: "找到了四角定位块，但没认出左下角旁边的小方向方块。",
    advice: "请确认左下角定位块右侧的小方块清晰无反光或污渍，再从正上方重拍。",
  },
  card_mirrored: {
    title: "照片被镜像翻转了",
    reason: "识别到测试卡画面左右镜像，格子顺序与实物相反。",
    advice: "请关闭相机镜像，或改用后置摄像头重新拍摄。",
  },
  card_too_skewed: {
    title: "拍摄角度太斜",
    reason: "测试卡透视变形过大，格子位置无法准确拉正。",
    advice: "请把测试卡平放，手机拿在正上方尽量水平重拍。",
  },
  card_low_resolution: {
    title: "卡片在照片里太小",
    reason: "测试卡所占像素太少，量不出准确的格子深浅。",
    advice: "请拿近一点拍，让测试卡占满画面大部分区域（四周稍留底板即可）。",
  },
});

function toFiniteNumber(value) {
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

function formatThicknessText(thicknessMm, surfaceEntry = false) {
  if (surfaceEntry || isSurfaceKey(thicknessMm)) return "表面通用";
  const n = toFiniteNumber(thicknessMm);
  if (n == null || n <= 0) return "";
  const text = Math.abs(n - Math.round(n)) < 1e-9 ? String(Math.round(n)) : String(Number(n.toFixed(2)));
  return `${text} mm`;
}

/**
 * 规整 `GET /api/material-lab/calibrations` 返回的摘要列表（保留服务端时间倒序并去重）。
 */
export function normalizeCalibrationSummaries(rawResult) {
  const rawList = Array.isArray(rawResult)
    ? rawResult
    : Array.isArray(rawResult?.calibrations)
      ? rawResult.calibrations
      : [];
  const seen = new Set();
  const list = [];
  for (const item of rawList) {
    if (!item || typeof item !== "object") continue;
    const calibrationId = String(item.calibration_id ?? "").trim();
    if (!calibrationId || seen.has(calibrationId)) continue;
    seen.add(calibrationId);
    const thicknessMm = toFiniteNumber(item.thickness_mm);
    const createdAt = toFiniteNumber(item.created_at);
    list.push({
      calibration_id: calibrationId,
      material: String(item.material ?? "").trim(),
      thickness_mm: thicknessMm != null && thicknessMm > 0 ? thicknessMm : null,
      surface_entry: item.surface_entry === true || isSurfaceKey(item.thickness_mm),
      test_type: String(item.test_type ?? "").trim() || "card",
      created_at: createdAt && createdAt > 0 ? Math.round(createdAt) : 0,
      status: String(item.status ?? "").trim() || "prepared",
      has_card_reading: item.has_card_reading === true,
      machine_id: String(item.machine_id ?? "").trim(),
      machine_name: String(item.machine_name ?? "").trim(),
    });
  }
  return list;
}

/** 格式化选卡下拉的显示文案：“材料 · 厚度 · 生成时间 · 机器名”。 */
export function formatTestCardOptionLabel(card) {
  if (!card || typeof card !== "object") return "";
  const parts = [];
  const mat = String(card.material ?? "").trim();
  parts.push(mat || "未命名材料");
  const thick = formatThicknessText(card.thickness_mm, card.surface_entry === true);
  if (thick) parts.push(thick);
  const timeText = formatLinkHistoryTime(card.created_at);
  if (timeText) parts.push(timeText);
  const machineName = String(card.machine_name ?? "").trim();
  if (machineName) parts.push(machineName);
  return parts.join(" · ");
}

/** 仅在触屏/移动设备上返回 true，控制 `<input capture="environment">` 避免影响桌面选文件。 */
export function isTouchCameraDevice(win = globalThis.window, nav = globalThis.navigator) {
  const os = detectClientOs(nav);
  if (os === "android" || os === "ios") return true;
  const maxTouch = Number(nav?.maxTouchPoints) || 0;
  if (maxTouch <= 0) return false;
  try {
    if (typeof win?.matchMedia === "function") {
      return Boolean(win.matchMedia("(pointer: coarse)").matches);
    }
  } catch {
    return false;
  }
  return false;
}

/** 将读卡错误码与服务端原始报错转成清晰的中文原因与重拍建议。 */
export function formatCardReadError(errorCode, backendMessage = "") {
  const code = String(errorCode ?? "").trim();
  const rawMsg = String(backendMessage ?? "").trim();
  const guide = code && Object.prototype.hasOwnProperty.call(CARD_READ_ERROR_GUIDES, code)
    ? CARD_READ_ERROR_GUIDES[code]
    : null;
  if (guide) {
    return {
      code,
      title: guide.title,
      reason: rawMsg || guide.reason,
      advice: guide.advice,
    };
  }
  return {
    code,
    title: "读卡没有成功",
    reason: rawMsg || "未能完成测试卡识别。",
    advice: "请从正上方拍、让整张测试卡完整进画面并避开反光，然后重选照片再试。",
  };
}

/**
 * 按与后端 `laser_core::card_reader::read_test_card` 相同的公式推算摆正图分辨率与像素宽高。
 * 布局无效时返回 null。
 */
export function computeRectifiedGeometry(cardLayout) {
  const widthMm = toFiniteNumber(cardLayout?.width_mm);
  const heightMm = toFiniteNumber(cardLayout?.height_mm);
  if (!(widthMm > 0) || !(heightMm > 0)) return null;
  const maxDim = Math.max(widthMm, heightMm);
  const pxPerMm = Math.max(
    MIN_RECTIFIED_PX_PER_MM,
    Math.min(DEFAULT_RECTIFIED_PX_PER_MM, MAX_RECTIFIED_EDGE_PX / maxDim),
  );
  const rectWidthPx = Math.max(16, Math.round(widthMm * pxPerMm));
  const rectHeightPx = Math.max(16, Math.round(heightMm * pxPerMm));
  return {
    widthMm,
    heightMm,
    pxPerMm,
    rectWidthPx,
    rectHeightPx,
  };
}

function clampPct(value) {
  return Math.max(0, Math.min(100, Math.round(value * 1000) / 1000));
}

/**
 * 将 `card_layout` 中某一格（左下原点、y 向上、单位 mm）换算成摆正图（左上原点、y 向下）
 * 的像素与百分比位置，供摆正图上方叠加推荐描框。找不到格子或布局无效时返回 null。
 */
export function cardCellHighlightBox(cardLayout, cellNumber) {
  const geom = computeRectifiedGeometry(cardLayout);
  const targetNum = Math.round(Number(cellNumber));
  if (!geom || !Number.isInteger(targetNum) || targetNum < 1) return null;
  const cells = Array.isArray(cardLayout?.cells) ? cardLayout.cells : [];
  const cell = cells.find((c) => Math.round(Number(c?.cell_number)) === targetNum);
  if (!cell) return null;

  const xMm = toFiniteNumber(cell.x_mm);
  const yMm = toFiniteNumber(cell.y_mm);
  const sizeMm = toFiniteNumber(cell.size_mm);
  if (xMm == null || yMm == null || !(sizeMm > 0)) return null;

  const xPx = xMm * geom.pxPerMm;
  const yPx = (geom.heightMm - (yMm + sizeMm)) * geom.pxPerMm;
  const widthPx = sizeMm * geom.pxPerMm;
  const heightPx = sizeMm * geom.pxPerMm;

  const leftPct = clampPct((xPx / geom.rectWidthPx) * 100);
  const topPct = clampPct((yPx / geom.rectHeightPx) * 100);
  const rightPct = clampPct(((xPx + widthPx) / geom.rectWidthPx) * 100);
  const bottomPct = clampPct(((yPx + heightPx) / geom.rectHeightPx) * 100);
  const widthPct = Math.round(Math.max(0, rightPct - leftPct) * 1000) / 1000;
  const heightPct = Math.round(Math.max(0, bottomPct - topPct) * 1000) / 1000;
  if (!(widthPct > 0) || !(heightPct > 0)) return null;

  return {
    cellNumber: targetNum,
    xPx: Math.round(xPx * 100) / 100,
    yPx: Math.round(yPx * 100) / 100,
    widthPx: Math.round(widthPx * 100) / 100,
    heightPx: Math.round(heightPx * 100) / 100,
    leftPct,
    topPct,
    widthPct,
    heightPct,
  };
}

/** 构造摆正图上的推荐格叠加框列表（雕刻与照片同格时合并为双色 `both`）。 */
export function buildCardHighlightOverlays(cardLayout, { rasterCellNumber = null, photoCellNumber = null } = {}) {
  const rNum = Number.isInteger(Number(rasterCellNumber)) && Number(rasterCellNumber) > 0
    ? Math.round(Number(rasterCellNumber))
    : null;
  const pNum = Number.isInteger(Number(photoCellNumber)) && Number(photoCellNumber) > 0
    ? Math.round(Number(photoCellNumber))
    : null;

  if (rNum != null && pNum != null && rNum === pNum) {
    const box = cardCellHighlightBox(cardLayout, rNum);
    return box ? [{ ...box, kind: "both", label: "刻/照" }] : [];
  }
  const overlays = [];
  if (rNum != null) {
    const box = cardCellHighlightBox(cardLayout, rNum);
    if (box) overlays.push({ ...box, kind: "raster", label: "刻" });
  }
  if (pNum != null) {
    const box = cardCellHighlightBox(cardLayout, pNum);
    if (box) overlays.push({ ...box, kind: "photo", label: "照" });
  }
  return overlays;
}

/**
 * 将读卡返回的 `cells[]` 组织为二维表格数据（行从上到下与摆正图视觉一致：最高速度在上、最低速度在下；
 * 列从左到右按功率升序）。兼容非 5×5 行列数。
 */
export function buildCardCellMatrix(cells, { rows = null, columns = null, cardRecord = null } = {}) {
  const list = Array.isArray(cells) ? cells : [];
  if (list.length === 0) {
    return { colPowers: [], rows: [] };
  }
  const recordCellsByNum = new Map();
  if (Array.isArray(cardRecord?.cells)) {
    for (const rc of cardRecord.cells) {
      const num = Math.round(Number(rc?.cell_number));
      if (Number.isInteger(num) && num >= 1) recordCellsByNum.set(num, rc);
    }
  }
  const defaultPasses = Math.max(1, Math.round(Number(cardRecord?.passes ?? cardRecord?.fixed?.passes) || 1));
  const defaultInterval = toFiniteNumber(
    cardRecord?.fixed?.line_interval_mm
      ?? cardRecord?.line_interval_mm
      ?? cardRecord?.card_layout?.gray_strip?.pixel_size_mm,
  );

  const enriched = list
    .map((item, idx) => {
      const cellNumber = Math.round(Number(item?.cell_number)) || idx + 1;
      const recCell = recordCellsByNum.get(cellNumber);
      const power = Math.round(Number(item?.power ?? recCell?.power) || 0);
      const speed = Math.round(Number(item?.speed ?? recCell?.speed) || 0);
      const darknessRaw = toFiniteNumber(item?.darkness);
      const darkness = darknessRaw != null ? Math.max(0, Math.min(1, darknessRaw)) : 0;
      const passes = Math.max(1, Math.round(Number(item?.passes ?? recCell?.passes) || defaultPasses));
      const lineInterval = toFiniteNumber(recCell?.line_interval_mm ?? recCell?.pixel_size_mm ?? defaultInterval);
      return {
        cell_number: cellNumber,
        power,
        power_percent: powerScaleToPercent(power),
        speed,
        passes,
        darkness,
        uneven: Boolean(item?.uneven),
        line_interval_mm: lineInterval && lineInterval > 0 ? lineInterval : null,
        row: Math.round(Number(recCell?.row)) || null,
        column: Math.round(Number(recCell?.column)) || null,
      };
    })
    .sort((a, b) => a.cell_number - b.cell_number);

  const hasExplicitCoords = enriched.every((c) => c.row != null && c.column != null);
  let rowGroups = [];

  if (hasExplicitCoords) {
    const byRow = new Map();
    for (const cell of enriched) {
      if (!byRow.has(cell.row)) byRow.set(cell.row, []);
      byRow.get(cell.row).push(cell);
    }
    const sortedRowNums = [...byRow.keys()].sort((a, b) => b - a);
    rowGroups = sortedRowNums.map((rowNum) => {
      const rowCells = byRow.get(rowNum).sort((a, b) => a.column - b.column);
      return {
        rowIndex: rowNum,
        speed: rowCells[0]?.speed ?? 0,
        cells: rowCells,
      };
    });
  } else {
    const explicitCols = Math.round(Number(columns ?? cardRecord?.columns)) || 0;
    const explicitRows = Math.round(Number(rows ?? cardRecord?.rows)) || 0;
    const uniquePowers = [...new Set(enriched.map((c) => c.power))];
    const colCount = explicitCols > 0 && list.length % explicitCols === 0
      ? explicitCols
      : explicitRows > 0 && list.length % explicitRows === 0
        ? Math.round(list.length / explicitRows)
        : uniquePowers.length > 0 && list.length % uniquePowers.length === 0
          ? uniquePowers.length
          : Math.max(1, Math.round(Math.sqrt(list.length)));

    const rawRows = [];
    for (let i = 0; i < enriched.length; i += colCount) {
      const slice = enriched.slice(i, i + colCount);
      rawRows.push({
        rowIndex: rawRows.length + 1,
        speed: slice[0]?.speed ?? 0,
        cells: slice,
      });
    }
    // 卡片行 1（y_mm 最小，最低速度）在样板最下方，反转后与摆正图从上到下的视觉顺序一致
    rowGroups = rawRows.reverse();
  }

  const colCountMax = rowGroups.reduce((m, r) => Math.max(m, r.cells.length), 0);
  const colPowers = [];
  for (let col = 0; col < colCountMax; col += 1) {
    const sample = rowGroups[rowGroups.length - 1]?.cells[col] || rowGroups[0]?.cells[col];
    colPowers.push({
      power: sample?.power ?? 0,
      percent: sample ? sample.power_percent : 0,
    });
  }

  return { colPowers, rows: rowGroups };
}

function findUnmetWarning(warnings, prefix) {
  if (!Array.isArray(warnings)) return "";
  for (const w of warnings) {
    if (typeof w !== "string") continue;
    const trimmed = w.trim();
    if (trimmed.startsWith(`${prefix}：`) || trimmed.startsWith(`${prefix}:`)) {
      return trimmed.slice(prefix.length + 1).trim() || trimmed;
    }
  }
  return "";
}

function resolveSingleRecommendation({
  kind,
  baseRec,
  overrideCellNumber,
  cellsByNum,
  recordCellsByNum,
  defaultPasses,
  defaultInterval,
  warnings,
}) {
  const labelPrefix = kind === "photo" ? "照片" : "雕刻";
  const aiCellNumber = Math.round(Number(baseRec?.cell_number)) || null;
  const requestedOverride = Number.isInteger(Number(overrideCellNumber)) && Number(overrideCellNumber) > 0
    ? Math.round(Number(overrideCellNumber))
    : null;
  const isManualOverride = Boolean(
    requestedOverride != null
      && requestedOverride !== aiCellNumber
      && cellsByNum.has(requestedOverride),
  );
  const chosenCellNum = isManualOverride ? requestedOverride : aiCellNumber;
  const measuredCell = chosenCellNum != null ? cellsByNum.get(chosenCellNum) : null;
  const recCell = chosenCellNum != null ? recordCellsByNum.get(chosenCellNum) : null;

  if (!baseRec && !measuredCell) return null;

  const laserMaxPower = Math.round(
    Number(isManualOverride ? measuredCell.power : (baseRec?.laser_max_power ?? measuredCell?.power)) || 0,
  );
  const feedRate = Math.round(
    Number(isManualOverride ? measuredCell.speed : (baseRec?.feed_rate ?? measuredCell?.speed)) || 0,
  );
  const passes = Math.max(
    1,
    Math.round(
      Number(isManualOverride ? (recCell?.passes ?? defaultPasses) : (baseRec?.passes ?? recCell?.passes ?? defaultPasses)) || 1,
    ),
  );
  const darknessRaw = toFiniteNumber(isManualOverride ? measuredCell.darkness : (baseRec?.darkness ?? measuredCell?.darkness));
  const darkness = darknessRaw != null ? Math.max(0, Math.min(1, darknessRaw)) : 0;
  const uneven = Boolean(measuredCell?.uneven);
  const lineInterval = toFiniteNumber(recCell?.line_interval_mm ?? recCell?.pixel_size_mm ?? defaultInterval);

  // 是否达标以后端返回的 `met_target` 为唯一权威源，不在前端重复维护深浅阈值
  const metTarget = isManualOverride ? true : baseRec?.met_target !== false;
  let unmetNotice = "";
  if (!isManualOverride && !metTarget) {
    unmetNotice = findUnmetWarning(warnings, labelPrefix)
      || "未达到推荐门槛，建议加大功率或降低速度重烧，或在下方手动改选合适格子";
  } else if (isManualOverride && uneven) {
    unmetNotice = "改选的这格疑似烧焦或不均匀，请核对实物效果后再保存";
  }

  const midtoneRaw = kind === "photo" ? toFiniteNumber(baseRec?.midtone_gamma) : null;
  const midtoneGamma = midtoneRaw != null && midtoneRaw >= 0.4 && midtoneRaw <= 2.5
    ? Math.round(midtoneRaw * 100) / 100
    : null;

  return {
    kind,
    cell_number: chosenCellNum,
    ai_cell_number: aiCellNumber,
    is_manual_override: isManualOverride,
    laser_max_power: laserMaxPower,
    power_percent: powerScaleToPercent(laserMaxPower),
    feed_rate: feedRate,
    passes,
    darkness,
    uneven,
    line_interval_mm: lineInterval && lineInterval > 0 ? lineInterval : null,
    met_target: metTarget,
    unmet_notice: unmetNotice,
    ...(kind === "photo" ? { midtone_gamma: midtoneGamma } : {}),
  };
}

/**
 * 结合后端读卡结果、人工改选与标定记录，得出当前生效的雕刻 / 照片推荐参数。
 * 人工改选照片格时，中间调伽马仍沿用灰阶条标定值。
 */
export function resolveEffectiveRecommendations(reading, overrides = {}, cardRecord = null) {
  if (!reading || typeof reading !== "object") {
    return { raster: null, photo: null };
  }
  const cellsByNum = new Map();
  if (Array.isArray(reading.cells)) {
    for (const c of reading.cells) {
      const num = Math.round(Number(c?.cell_number));
      if (Number.isInteger(num) && num >= 1) cellsByNum.set(num, c);
    }
  }
  const recordCellsByNum = new Map();
  if (Array.isArray(cardRecord?.cells)) {
    for (const rc of cardRecord.cells) {
      const num = Math.round(Number(rc?.cell_number));
      if (Number.isInteger(num) && num >= 1) recordCellsByNum.set(num, rc);
    }
  }
  const defaultPasses = Math.max(1, Math.round(Number(cardRecord?.passes ?? cardRecord?.fixed?.passes) || 1));
  const defaultInterval = toFiniteNumber(
    cardRecord?.fixed?.line_interval_mm
      ?? cardRecord?.line_interval_mm
      ?? cardRecord?.card_layout?.gray_strip?.pixel_size_mm,
  );
  const warnings = Array.isArray(reading.warnings) ? reading.warnings : [];

  return {
    raster: resolveSingleRecommendation({
      kind: "raster",
      baseRec: reading.recommendations?.raster || null,
      overrideCellNumber: overrides?.rasterCellNumber ?? null,
      cellsByNum,
      recordCellsByNum,
      defaultPasses,
      defaultInterval,
      warnings,
    }),
    photo: resolveSingleRecommendation({
      kind: "photo",
      baseRec: reading.recommendations?.photo || null,
      overrideCellNumber: overrides?.photoCellNumber ?? null,
      cellsByNum,
      recordCellsByNum,
      defaultPasses,
      defaultInterval,
      warnings,
    }),
  };
}

/** 格式化单条推荐参数摘要：“功率 X% · 速度 Y mm/min · N 遍（深浅 Z）”，照片另附中间调。 */
export function formatRecommendationLine(rec, { includeMidtone = false } = {}) {
  if (!rec || typeof rec !== "object") return "";
  const pct = rec.power_percent != null ? rec.power_percent : powerScaleToPercent(rec.laser_max_power);
  const speed = Math.round(Number(rec.feed_rate) || 0);
  const passes = Math.max(1, Math.round(Number(rec.passes) || 1));
  const darkness = toFiniteNumber(rec.darkness);
  const darknessStr = darkness != null ? `（深浅 ${darkness.toFixed(2)}）` : "";
  const base = `功率 ${pct}% · 速度 ${speed} mm/min · ${passes} 遍${darknessStr}`;
  if (!includeMidtone) return base;
  const gamma = toFiniteNumber(rec.midtone_gamma);
  const gammaStr = gamma != null && gamma >= 0.4 && gamma <= 2.5
    ? `中间调 ${gamma.toFixed(2)}`
    : "中间调未标定";
  return `${base} · ${gammaStr}`;
}

/** 格式化读卡置信度摘要。 */
export function formatConfidenceSummary(quality) {
  const rawLevel = String(quality?.confidence ?? "").trim().toLowerCase();
  const level = rawLevel === "high" || rawLevel === "medium" || rawLevel === "low" ? rawLevel : "medium";
  const label = level === "high" ? "可信度高" : level === "low" ? "可信度较低" : "可信度中等";
  const text = String(quality?.summary ?? "").trim()
    || (level === "high"
      ? "读卡质量良好，可直接保存。"
      : level === "low"
        ? "读卡可信度较低，建议留意警告或在均匀光线下重拍。"
        : "读卡可用，建议核对实物效果后保存。");
  return { level, label, text };
}

/**
 * 构造雕刻参数保存请求体（`POST /api/material-lab/select-cell`）：
 * `save_to` 按 `alsoUpdateLibrary` 取 `"both"` 或 `"machine"`。
 * 非法参数返回 `{ error }`。
 */
export function buildCardRasterSavePayload({
  calibrationId = "",
  target = "",
  material = "",
  thicknessMm = null,
  surfaceEntry = false,
  rec = null,
  alsoUpdateLibrary = false,
} = {}) {
  const calId = String(calibrationId ?? "").trim();
  const tgt = String(target ?? "").trim();
  const mat = String(material ?? "").trim();
  const cellNumber = Math.round(Number(rec?.cell_number));
  const thickNum = toFiniteNumber(thicknessMm);
  if (!calId) return { error: "缺少测试卡编号" };
  if (!tgt) return { error: "缺少当前连接的机器地址" };
  if (!mat) return { error: "缺少材料名称" };
  if (!Number.isInteger(cellNumber) || cellNumber < 1) return { error: "缺少有效的雕刻推荐格" };
  if (!surfaceEntry && !(thickNum > 0)) return { error: "缺少有效的材料厚度" };

  return {
    payload: {
      calibration_id: calId,
      cell_number: cellNumber,
      material: mat,
      ...(thickNum > 0 ? { thickness_mm: thickNum } : {}),
      ...(surfaceEntry ? { surface: true } : {}),
      laser_mode: "engrave",
      engraving_mode: "raster",
      save_to: alsoUpdateLibrary ? "both" : "machine",
      target: tgt,
    },
  };
}

/**
 * 构造照片参数保存请求体（`POST /api/machines { action: "set_material_params" }`）：
 * 通用库没有独立的照片槽位，照片参数永远只存这台机器、不写入通用材料库；
 * 固定 `mode: "photo"`、`source: "test_card"`，附 `calibration_id` 与可选 `midtone_gamma`。
 * 非法参数返回 `{ error }`。
 */
export function buildCardPhotoSavePayload({
  calibrationId = "",
  target = "",
  material = "",
  thicknessMm = null,
  surfaceEntry = false,
  rec = null,
} = {}) {
  const calId = String(calibrationId ?? "").trim();
  const tgt = String(target ?? "").trim();
  const mat = String(material ?? "").trim();
  const thickNum = toFiniteNumber(thicknessMm);
  if (!calId) return { error: "缺少测试卡编号" };
  if (!tgt) return { error: "缺少当前连接的机器地址" };
  if (!mat) return { error: "缺少材料名称" };
  if (!surfaceEntry && !(thickNum > 0)) return { error: "缺少有效的材料厚度" };
  if (!rec || typeof rec !== "object") return { error: "缺少有效的照片推荐参数" };

  const power = Math.round(Number(rec.laser_max_power));
  const feedRate = Math.round(Number(rec.feed_rate));
  const passes = Math.max(1, Math.round(Number(rec.passes) || 1));
  if (!Number.isFinite(power) || power < 0 || power > 1000) return { error: "照片激光功率超出范围" };
  if (!Number.isFinite(feedRate) || feedRate < 1) return { error: "照片雕刻速度无效" };
  if (!Number.isInteger(passes) || passes < 1 || passes > 100) return { error: "照片雕刻遍数无效" };

  const params = {
    laser_max_power: power,
    feed_rate: feedRate,
    passes,
  };
  const interval = toFiniteNumber(rec.line_interval_mm);
  if (interval != null && interval > 0) {
    params.line_interval_mm = interval;
  }
  const gamma = toFiniteNumber(rec.midtone_gamma);
  if (gamma != null && gamma >= 0.4 && gamma <= 2.5) {
    params.midtone_gamma = Math.round(gamma * 1000) / 1000;
  }

  return {
    payload: {
      action: "set_material_params",
      target: tgt,
      material: mat,
      ...(surfaceEntry ? { surface: true } : { thickness_mm: thickNum }),
      mode: "photo",
      params,
      source: "test_card",
      calibration_id: calId,
    },
  };
}

/**
 * 汇总雕刻 → 照片两步保存的结果反馈，明确告知用户哪一份已存、哪一份没存。
 * `results`: `Array<{ key: "raster" | "photo", label: string, ok: boolean, error?: string, syncedLibrary?: boolean }>`
 */
export function summarizeCardSaveOutcome({ machineName = "", results = [] } = {}) {
  const list = Array.isArray(results) ? results : [];
  const okItems = list.filter((item) => item?.ok);
  const failItems = list.filter((item) => !item?.ok);
  const displayName = String(machineName || "").trim() || "这台机器";

  if (failItems.length === 0 && okItems.length > 0) {
    const syncedLib = okItems.some((item) => item.syncedLibrary);
    const suffix = syncedLib ? "（雕刻参数已同步更新通用推荐）" : "";
    return {
      tone: "ok",
      anySaved: true,
      text: `已存到 ${displayName}，之后这台机器雕这种材料会自动用这组参数${suffix}`,
    };
  }
  if (okItems.length > 0 && failItems.length > 0) {
    const savedDesc = okItems
      .map((item) => (item.syncedLibrary ? `${item.label}（已同步通用推荐）` : item.label))
      .join("、");
    const failedDesc = failItems
      .map((item) => `${item.label}（${item.error || "保存失败"}）`)
      .join("；");
    return {
      tone: "bad",
      anySaved: true,
      text: `部分保存成功：已保存 ${savedDesc}；未保存 ${failedDesc}`,
    };
  }
  const failedDesc = failItems
    .map((item) => `${item.label}（${item.error || "保存失败"}）`)
    .join("；");
  return {
    tone: "bad",
    anySaved: false,
    text: failedDesc ? `保存没有成功：${failedDesc}` : "没有可保存的推荐参数",
  };
}
