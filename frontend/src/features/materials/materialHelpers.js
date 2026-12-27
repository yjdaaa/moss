/**
 * 新版材料、试刻与校准界面的纯展示/数据转换逻辑（零 React 依赖，便于单元测试）。
 */

import { buildMaterialDualRows, findMachineMaterialEntry, MACHINE_MATERIAL_MODES } from "../../shared/materials/machineMaterials.js";
import { isSurfaceKey, powerScaleToPercent } from "./materialLabState.js";

/** 材料详情四行用途定义（顺序严格对齐原型：描边、涂满、照片、切断）。 */
export const MATERIAL_PURPOSE_LIST = Object.freeze([
  { mode: "outline", title: "描边", description: "刻字、刻线条" },
  { mode: "raster", title: "涂满", description: "实心的字和图案" },
  { mode: "photo", title: "照片", description: "有深有浅的图" },
  { mode: "cut", title: "切断", description: "沿着边切下来" },
]);

export const BORROWED_UNTESTED_MARKER = "还没试过";

export function isUntestedBorrowedNotes(notes) {
  const text = String(notes ?? "").trim();
  return Boolean(text && text.includes(BORROWED_UNTESTED_MARKER));
}

function hasValidCellParams(cell) {
  if (!cell || typeof cell !== "object") return false;
  const power = Number(cell.laser_max_power);
  const feed = Number(cell.feed_rate);
  return Number.isFinite(power) && power >= 0 && Number.isFinite(feed) && feed > 0;
}

/** 格式化材料厚度摘要：`"3 mm、5 mm"` / `"表面"` / `"未设厚度"`。 */
export function formatThicknessSummary(materialObj) {
  const keys = Object.keys(materialObj?.thicknesses || {});
  if (keys.length === 0) return "未设厚度";
  const sorted = [...keys].sort((a, b) => {
    if (isSurfaceKey(a)) return 1;
    if (isSurfaceKey(b)) return -1;
    return (Number(a) || 0) - (Number(b) || 0);
  });
  return sorted
    .map((key) => (isSurfaceKey(key) ? "表面" : `${key} mm`))
    .join("、");
}

/** 排序后的材料厚度键列表（数字升序，surface 放最后）。 */
export function sortedThicknessKeys(materialObj) {
  const keys = Object.keys(materialObj?.thicknesses || {});
  return [...keys].sort((a, b) => {
    if (isSurfaceKey(a)) return 1;
    if (isSurfaceKey(b)) return -1;
    return (Number(a) || 0) - (Number(b) || 0);
  });
}

/**
 * 判断材料列表一行显示的真实来源：
 * - 任一厚度、任一用途在当前已连接且已登记机器名册里有实测记录 → `"这台机器试过"`；
 * - 否则只要通用库里有至少一条有效参数且非纯借用未试过条目 → `"通用推荐"`；
 * - 否则 → `"没试过"`。
 */
export function resolveMaterialListSource(materialName, materialObj, registeredMachine = null) {
  const thicknesses = materialObj?.thicknesses && typeof materialObj.thicknesses === "object"
    ? materialObj.thicknesses
    : {};
  const thickKeys = Object.keys(thicknesses);
  const aliases = Array.isArray(materialObj?.aliases) ? materialObj.aliases : [];

  if (registeredMachine && (registeredMachine.id || registeredMachine.display_name)) {
    for (const thickKey of thickKeys) {
      for (const { id: mode } of MACHINE_MATERIAL_MODES) {
        if (findMachineMaterialEntry(registeredMachine, materialName, aliases, thickKey, mode)) {
          return { kind: "machine", label: "这台机器试过" };
        }
      }
    }
  }

  let hasAnyValid = false;
  let hasVerifiedLibrary = false;
  for (const thickObj of Object.values(thicknesses)) {
    if (!thickObj || typeof thickObj !== "object") continue;
    const cells = [thickObj.engrave?.raster, thickObj.engrave?.outline, thickObj.cut];
    for (const cell of cells) {
      if (!hasValidCellParams(cell)) continue;
      hasAnyValid = true;
      if (!isUntestedBorrowedNotes(cell.notes)) {
        hasVerifiedLibrary = true;
      }
    }
  }

  if (hasVerifiedLibrary) {
    return { kind: "library", label: "通用推荐" };
  }
  if (hasAnyValid) {
    return { kind: "untested", label: "没试过" };
  }
  return { kind: "untested", label: "没试过" };
}

function compactParamsValue(entry) {
  if (!hasValidCellParams(entry)) return "";
  const pct = powerScaleToPercent(entry.laser_max_power);
  const feed = Math.round(Number(entry.feed_rate));
  const passes = Math.max(1, Math.round(Number(entry.passes) || 1));
  return passes > 1 ? `${pct}% · ${feed} · ${passes}遍` : `${pct}% · ${feed}`;
}

/**
 * 构造材料详情页的四行参数（描边 / 涂满 / 照片 / 切断），按原型展示且全部来自真实数据。
 */
export function buildDetailPurposeRows({
  materialsMap = {},
  materialName = "",
  thicknessKey = "",
  registeredMachine = null,
} = {}) {
  const dual = buildMaterialDualRows({
    materialsMap,
    materialName,
    thicknessKey,
    registeredMachine,
  });
  const byMode = new Map(dual.rows.map((r) => [r.mode, r]));
  const mat = materialsMap?.[materialName] || null;
  const aliases = Array.isArray(mat?.aliases) ? mat.aliases : [];
  const thickObj = mat?.thicknesses?.[thicknessKey] || null;
  const surface = isSurfaceKey(thicknessKey);

  const items = MATERIAL_PURPOSE_LIST
    .filter((item) => !(surface && item.mode === "cut"))
    .map((item) => {
      const dualRow = byMode.get(item.mode);
      const machineHit = dual.connectedRegistered
        ? findMachineMaterialEntry(registeredMachine, materialName, aliases, thicknessKey, item.mode)
        : null;
      const machineRasterHit = dual.connectedRegistered && item.mode === "photo"
        ? findMachineMaterialEntry(registeredMachine, materialName, aliases, thicknessKey, "raster")
        : null;
      const libCell = !thickObj
        ? null
        : item.mode === "cut"
          ? thickObj.cut || null
          : item.mode === "outline"
            ? thickObj.engrave?.outline || null
            : thickObj.engrave?.raster || null;

      let effectiveEntry = null;
      let sourceKind = "untested";
      let sourceTag = "没试过";

      if (machineHit?.entry && hasValidCellParams(machineHit.entry)) {
        effectiveEntry = machineHit.entry;
        sourceKind = "machine";
        sourceTag = "这台机器试过";
      } else if (item.mode === "photo" && machineRasterHit?.entry && hasValidCellParams(machineRasterHit.entry)) {
        effectiveEntry = { ...machineRasterHit.entry, midtone_gamma: 1 };
        sourceKind = "machine_fallback";
        sourceTag = "沿用涂满实测";
      } else if (hasValidCellParams(libCell)) {
        effectiveEntry = libCell;
        if (isUntestedBorrowedNotes(libCell.notes)) {
          sourceKind = "untested";
          sourceTag = "借用参考 · 没试过";
        } else {
          sourceKind = "library";
          sourceTag = "通用推荐";
        }
      }

      const valueText = effectiveEntry ? compactParamsValue(effectiveEntry) : "没试过";
      const subtitle = effectiveEntry
        ? `${item.description} · ${sourceTag}`
        : item.description;

      return {
        mode: item.mode,
        title: item.title,
        description: item.description,
        subtitle,
        sourceKind,
        sourceTag,
        valueText,
        hasEffective: Boolean(effectiveEntry),
        hasMachineValue: Boolean(dualRow?.hasMachineValue),
        canClear: Boolean(dualRow?.canClear),
        libraryFallbackText: dualRow?.libraryFallbackText || "",
        effectiveEntry,
      };
    });

  return {
    connectedRegistered: dual.connectedRegistered,
    machineName: dual.machineName,
    headerNotice: dual.headerNotice,
    rows: items,
  };
}

/**
 * 没试过的材料借用相近材料参数：复制源材料最接近厚度的参数，并标明“还没试过”。
 * 提交到 `/api/material-lab/manage` 时照样走后端材料安全校验（如 PVC 会被后端拒）。
 */
export function buildBorrowedMaterialPayload({
  name = "",
  thicknessMm = 3,
  surfaceOnly = false,
  sourceMaterialName = "",
  sourceMaterialObj = null,
} = {}) {
  const trimmedName = String(name || "").trim();
  if (!trimmedName) return { error: "材料名称不能为空" };
  if (!sourceMaterialObj || typeof sourceMaterialObj !== "object") {
    return { error: "请先选择一种要借用参数的相近材料" };
  }
  const thickNum = Number(thicknessMm);
  if (!surfaceOnly && (!Number.isFinite(thickNum) || thickNum <= 0)) {
    return { error: "厚度必须是大于 0 的数字" };
  }

  const srcThicknesses = sourceMaterialObj.thicknesses || {};
  const srcKeys = Object.keys(srcThicknesses);
  if (srcKeys.length === 0) return { error: "选中的相近材料没有可借用的参数" };

  let pickedKey = srcKeys[0];
  if (!surfaceOnly) {
    const numericKeys = srcKeys.filter((k) => !isSurfaceKey(k) && Number.isFinite(Number(k)));
    if (numericKeys.length > 0) {
      pickedKey = numericKeys.reduce((best, key) =>
        Math.abs(Number(key) - thickNum) < Math.abs(Number(best) - thickNum) ? key : best,
      );
    }
  } else if (Object.prototype.hasOwnProperty.call(srcThicknesses, "surface")) {
    pickedKey = "surface";
  }

  const srcEntry = srcThicknesses[pickedKey] || {};
  const borrowedNote = `借用「${sourceMaterialName || "相近材料"}」参考参数，${BORROWED_UNTESTED_MARKER}`;
  const cloneCell = (cell, fallback) => {
    const base = hasValidCellParams(cell) ? cell : fallback;
    return {
      laser_min_power: Number(base.laser_min_power) || 0,
      laser_max_power: Math.round(Number(base.laser_max_power) || 400),
      feed_rate: Math.round(Number(base.feed_rate) || 1500),
      travel_rate: Math.round(Number(base.travel_rate) || 3000),
      passes: Math.max(1, Math.min(5, Math.round(Number(base.passes) || 1))),
      pixel_size_mm: Number(base.pixel_size_mm) > 0 ? Number(base.pixel_size_mm) : 0.1,
      threshold: Number.isFinite(Number(base.threshold)) ? Number(base.threshold) : -1,
      notes: borrowedNote,
      title: "",
    };
  };

  const rasterCell = cloneCell(srcEntry.engrave?.raster, {
    laser_max_power: 400,
    feed_rate: 1500,
    passes: 1,
    pixel_size_mm: 0.1,
  });
  const outlineCell = srcEntry.engrave?.outline
    ? cloneCell(srcEntry.engrave.outline, rasterCell)
    : null;
  const cutCell = !surfaceOnly && srcEntry.cut
    ? cloneCell(srcEntry.cut, { laser_max_power: 750, feed_rate: 360, passes: 2, pixel_size_mm: 0.1 })
    : null;

  const targetKey = surfaceOnly ? "surface" : String(thickNum);
  const thicknessObj = {
    engrave: {
      raster: rasterCell,
      ...(outlineCell ? { outline: outlineCell } : {}),
    },
    ...(cutCell ? { cut: cutCell } : {}),
  };

  return {
    payload: {
      action: "save",
      material: trimmedName,
      ...(surfaceOnly ? { surface: true } : { thickness_mm: thickNum }),
      thicknesses: { [targetKey]: thicknessObj },
      laser_mode: "engrave",
      engraving_mode: "raster",
      laser_max_power: rasterCell.laser_max_power,
      feed_rate: rasterCell.feed_rate,
      passes: rasterCell.passes,
      pixel_size_mm: rasterCell.pixel_size_mm,
      notes: borrowedNote,
    },
    borrowedSummary: `功率 ${powerScaleToPercent(rasterCell.laser_max_power)}% · 速度 ${rasterCell.feed_rate} mm/min`,
  };
}

/**
 * 将试刻格子排布为与用户手里板子一致的视觉方向（上方 = 大 row / 高 Y，下方 = row 1 / 低 Y），
 * 同时严格保留每个格子的原始 `cell_number`（1-based）和 `index`（0-based）。
 */
export function arrangeCellsForBoard(cells = [], { rows = 0, columns = 0, testType = "matrix" } = {}) {
  const list = Array.isArray(cells) ? cells : [];
  if (list.length === 0) return [];

  const enriched = list.map((cell, index) => ({
    cell,
    index,
    cellNumber: Math.round(Number(cell?.cell_number)) || index + 1,
    row: Number.isFinite(Number(cell?.row)) ? Math.round(Number(cell.row)) : null,
    column: Number.isFinite(Number(cell?.column)) ? Math.round(Number(cell.column)) : null,
  }));

  if (testType === "interval") {
    return [{ rowIndex: 1, cells: enriched }];
  }

  const hasCoords = enriched.every((item) => item.row != null && item.column != null);
  if (hasCoords) {
    const byRow = new Map();
    for (const item of enriched) {
      if (!byRow.has(item.row)) byRow.set(item.row, []);
      byRow.get(item.row).push(item);
    }
    return [...byRow.keys()]
      .sort((a, b) => b - a)
      .map((rowIndex) => ({
        rowIndex,
        cells: byRow.get(rowIndex).sort((a, b) => a.column - b.column),
      }));
  }

  const colCount = Math.round(Number(columns)) > 0
    ? Math.round(Number(columns))
    : Math.round(Number(rows)) > 0 && list.length % Math.round(Number(rows)) === 0
      ? Math.round(list.length / Math.round(Number(rows)))
      : Math.max(1, Math.round(Math.sqrt(list.length)));

  const grouped = [];
  for (let i = 0; i < enriched.length; i += colCount) {
    grouped.push({
      rowIndex: grouped.length + 1,
      cells: enriched.slice(i, i + colCount),
    });
  }
  return grouped.reverse();
}

/**
 * 诚实汇总试刻第 4 步“存好了”的说明：实际更新了哪几项就写哪几项，不夸大覆盖范围。
 */
export function formatSavedTestBurnOutcome({
  material = "",
  thickness = "",
  updatedModes = [],
  saveTo = "machine",
  machineName = "",
  syncedLibrary = false,
  paramsLine = "",
} = {}) {
  const thickText = isSurfaceKey(thickness) ? "表面" : thickness ? `${thickness} mm` : "";
  const subject = [material, thickText].filter(Boolean).join(" ");
  const modes = (Array.isArray(updatedModes) ? updatedModes : []).filter(Boolean);
  const modeText = modes.length > 0 ? modes.join("、") : "所选用途";

  let scopeText = "通用推荐已更新。";
  if (saveTo === "machine") {
    scopeText = syncedLibrary
      ? `已存给「${machineName || "这台机器"}」，涂满参数也已同步到通用推荐。`
      : `只对「${machineName || "这台机器"}」有效，换一台机器不受影响。`;
  } else if (saveTo === "both") {
    scopeText = `已同时存给「${machineName || "这台机器"}」和通用推荐。`;
  }

  return {
    headline: paramsLine ? `${subject} 以后就用 ${paramsLine}` : `${subject} 参数已存好`,
    detail: `这次更新了：${modeText}。${scopeText}`,
  };
}
