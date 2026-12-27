/** 材料库里不分厚度的“表面通用”条目键（对齐 LightBurn No thickness 条目，只存雕刻参数）。 */
export const SURFACE_THICKNESS_KEY = "surface";

export function isSurfaceKey(key) {
  return String(key ?? "").trim() === SURFACE_THICKNESS_KEY;
}

/** 0–1000 整数 S 值换算为前端展示的 0–100% 功率（保留 1 位小数）。 */
export function powerScaleToPercent(sValue) {
  const num = Number(sValue);
  if (!Number.isFinite(num)) return 0;
  return Number((Math.round(num) / 10).toFixed(1));
}
