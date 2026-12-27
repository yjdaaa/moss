/**
 * 材料新建、编辑与删除请求体构造纯逻辑。
 * 从 `components/MaterialModal.jsx` 抽离，供新旧材料界面与单元测试共用，零 React 依赖。
 */

import { thicknessesEqual } from "../../shared/materials/materialSelectState.js";

export function parseThicknessList(str) {
  return String(str || "")
    .split(/[,，\s]+/)
    .map((s) => s.trim())
    .filter(Boolean)
    .map(Number)
    .filter((n) => Number.isFinite(n) && n > 0);
}

function findExistingThickness(existingThicknesses, thickNum, laserMode, engravingMode) {
  if (!existingThicknesses || typeof existingThicknesses !== "object") {
    return { matchedKey: null, cell: null };
  }
  const matchedKey = Object.keys(existingThicknesses).find((k) => thicknessesEqual(k, thickNum)) ?? null;
  if (!matchedKey) {
    return { matchedKey: null, cell: null };
  }
  const entry = existingThicknesses[matchedKey];
  if (!entry || typeof entry !== "object") {
    return { matchedKey, cell: null };
  }
  const cell = laserMode === "cut" ? entry.cut || null : entry.engrave?.[engravingMode] || null;
  return { matchedKey, cell };
}

export function formatFeedRateHint(feedRate) {
  const num = Number(feedRate);
  if (feedRate === "" || feedRate === null || feedRate === undefined || !Number.isFinite(num) || num <= 0) {
    return "约 — mm/s";
  }
  return `约 ${Number((num / 60).toFixed(1))} mm/s`;
}

export function buildMaterialSavePayload({
  material,
  thickList,
  power,
  feedRate: feedRateInput,
  speed,
  laserMode = "engrave",
  engravingMode = "raster",
  feedRateOverride,
  passesOverride,
  existingThicknesses,
  targetThickness,
  paramsChanged = true,
  pruneMissingThicknesses = false,
  surfaceOnly = false,
}) {
  const normalizedLaserMode = !surfaceOnly && (laserMode === "cut" || engravingMode === "cut") ? "cut" : "engrave";
  const normalizedEngravingMode = engravingMode === "outline" ? "outline" : "raster";
  const laserMaxPower = Math.round((Number(power) / 100) * 1000);
  const feedRate = Number.isFinite(Number(feedRateOverride)) && Number(feedRateOverride) > 0
    ? Math.round(Number(feedRateOverride))
    : Number.isFinite(Number(feedRateInput)) && Number(feedRateInput) > 0
      ? Math.round(Number(feedRateInput))
      : Math.round(Number(speed) * 60);
  const speedMms = Number((feedRate / 60).toFixed(2));
  const defaultPasses = Number.isInteger(Number(passesOverride)) && Number(passesOverride) >= 1
    ? Number(passesOverride)
    : 1;
  const baseCell = {
    laser_min_power: 0,
    laser_max_power: laserMaxPower,
    feed_rate: feedRate,
    travel_rate: 3000,
    threshold: -1,
    passes: defaultPasses,
    pixel_size_mm: 0.1,
  };
  if (surfaceOnly) {
    const prev = existingThicknesses?.surface?.engrave?.[normalizedEngravingMode] || null;
    const nextCell = prev
      ? {
          ...prev,
          laser_min_power: prev.laser_min_power ?? 0,
          laser_max_power: paramsChanged ? laserMaxPower : (prev.laser_max_power ?? laserMaxPower),
          feed_rate: paramsChanged ? feedRate : (prev.feed_rate ?? feedRate),
          travel_rate: prev.travel_rate ?? 3000,
          threshold: prev.threshold ?? -1,
          passes: prev.passes ?? defaultPasses,
          pixel_size_mm: prev.pixel_size_mm ?? 0.1,
        }
      : { ...baseCell };
    const payload = {
      action: "save",
      material,
      surface: true,
      thicknesses: {
        surface: {
          engrave: { [normalizedEngravingMode]: nextCell },
        },
      },
      power_percent: Number(power),
      speed_mms: speedMms,
      laser_mode: "engrave",
      engraving_mode: normalizedEngravingMode,
      laser_max_power: laserMaxPower,
      feed_rate: feedRate,
    };
    if (pruneMissingThicknesses) {
      payload.prune_missing_thicknesses = true;
    }
    return payload;
  }
  const thicknesses = {};
  for (const th of thickList) {
    const { matchedKey, cell: prev } = findExistingThickness(
      existingThicknesses,
      th,
      normalizedLaserMode,
      normalizedEngravingMode,
    );
    const outKey = matchedKey ?? String(th);
    const isTarget = targetThickness == null || thicknessesEqual(th, targetThickness);
    if (prev) {
      const shouldUpdateThisThick = paramsChanged && isTarget;
      const nextCell = {
        ...prev,
        laser_min_power: prev.laser_min_power ?? 0,
        laser_max_power: shouldUpdateThisThick ? laserMaxPower : (prev.laser_max_power ?? laserMaxPower),
        feed_rate: shouldUpdateThisThick ? feedRate : (prev.feed_rate ?? feedRate),
        travel_rate: prev.travel_rate ?? 3000,
        threshold: prev.threshold ?? -1,
        passes: prev.passes ?? defaultPasses,
        pixel_size_mm: prev.pixel_size_mm ?? 0.1,
      };
      thicknesses[outKey] =
        normalizedLaserMode === "cut"
          ? { cut: nextCell }
          : { engrave: { [normalizedEngravingMode]: nextCell } };
    } else if (matchedKey && (!paramsChanged || !isTarget)) {
      // 该厚度原本存在于材料库但未配置当前模式：传空对象防止被 prune 误删，同时绝不捏造未存模式的参数
      thicknesses[outKey] = {};
    } else {
      const nextCell = { ...baseCell };
      thicknesses[outKey] =
        normalizedLaserMode === "cut"
          ? { cut: nextCell }
          : { engrave: { [normalizedEngravingMode]: nextCell } };
    }
  }
  const payload = {
    action: "save",
    material,
    thicknesses,
    power_percent: Number(power),
    speed_mms: speedMms,
    laser_mode: normalizedLaserMode,
    engraving_mode: normalizedLaserMode === "cut" ? "" : normalizedEngravingMode,
    // 兼容单厚度字段
    thickness_mm: thickList[0],
    laser_max_power: laserMaxPower,
    feed_rate: feedRate,
  };
  if (pruneMissingThicknesses) {
    payload.prune_missing_thicknesses = true;
  }
  return payload;
}

export function buildMaterialDeletePayload(material) {
  return {
    action: "delete",
    material,
    thickness_mm: 0,
    confirmed: true,
  };
}

/** 判断材料编辑弹窗初始数据是否对应仅含 `surface`（表面通用）条目的材料（C1-5）。 */
export function isSurfaceOnlyModalData(initialData) {
  if (!initialData || typeof initialData !== "object") return false;
  const numericList = Array.isArray(initialData.thicknesses)
    ? initialData.thicknesses.filter((t) => Number.isFinite(Number(t)) && Number(t) > 0)
    : [];
  if (numericList.length > 0) return false;
  if (initialData.surface === true) return true;
  if (String(initialData.target_thickness ?? "").trim() === "surface") return true;
  if (
    Array.isArray(initialData.thicknesses)
    && initialData.thicknesses.some((t) => String(t ?? "").trim() === "surface")
  ) {
    return true;
  }
  const existing = initialData.existing_thicknesses;
  if (existing && typeof existing === "object" && Object.prototype.hasOwnProperty.call(existing, "surface")) {
    const hasNumericExisting = Object.keys(existing).some((k) => Number.isFinite(Number(k)) && Number(k) > 0);
    if (!hasNumericExisting) return true;
  }
  return false;
}
