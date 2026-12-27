/**
 * 粗滑杆（RecipeSlider）纯逻辑与配方推荐值来源解析：
 * - 推荐值仅来自真实机器实测或真实通用材料库（排除借用未试过与缺省值），拿不到返回 null；
 * - 鼠标/触屏拖到推荐值附近轻轻吸附，键盘与读屏逐格调节不受吸附影响；
 * - 触屏手势方向锁定：竖着滑页面绝不误改滑杆数值。
 */

import { findMachineMaterialEntry } from "../../shared/materials/machineMaterials.js";
import { thicknessesEqual } from "../../shared/materials/materialSelectState.js";
import { powerScaleToPercent } from "../../shared/materials/materialUnits.js";
import { isUntestedBorrowedNotes } from "./materialHelpers.js";

function hasValidParams(entry) {
  if (!entry || typeof entry !== "object") return false;
  const power = Number(entry.laser_max_power);
  const feed = Number(entry.feed_rate);
  return Number.isFinite(power) && power >= 0 && Number.isFinite(feed) && feed > 0;
}

function findLibraryCell(materials, materialName, thicknessKey, mode) {
  const mat = materials && materialName ? materials[materialName] : null;
  if (!mat || typeof mat !== "object") return null;
  const thicknesses = mat.thicknesses && typeof mat.thicknesses === "object" ? mat.thicknesses : {};
  const keyStr = String(thicknessKey ?? "");
  const matchedKey = Object.prototype.hasOwnProperty.call(thicknesses, keyStr)
    ? keyStr
    : Object.keys(thicknesses).find((k) => thicknessesEqual(k, keyStr));
  const thickObj = matchedKey ? thicknesses[matchedKey] : null;
  if (!thickObj || typeof thickObj !== "object") return null;
  if (mode === "cut") return thickObj.cut || null;
  if (mode === "outline") return thickObj.engrave?.outline || null;
  return thickObj.engrave?.raster || null;
}

/**
 * 解析当前配方弹层的真实推荐功率（%）与速度（mm/min）：
 * - `libraryReady` 为假或查无真实条目时返回 null，绝不拿默认初始值冒充推荐；
 * - 通用库条目带“还没试过”借用标记时不算推荐值；
 * - 选“所有机器都用”（`saveTarget === "library"`）时仅取通用库真实条目；
 * - 其余情况优先取当前已登记机器实测（照片未单独实测时沿用光栅实测），再回退通用库真实条目。
 */
export function resolveRecipeRecommendations({
  materials = {},
  materialName = "",
  thicknessKey = "",
  mode = "raster",
  registeredMachine = null,
  saveTarget = "",
  libraryReady = true,
} = {}) {
  const empty = { power: null, feedRate: null, source: null };
  if (!libraryReady || !materialName) return empty;

  const aliases = Array.isArray(materials?.[materialName]?.aliases)
    ? materials[materialName].aliases
    : [];

  const libCell = findLibraryCell(materials, materialName, thicknessKey, mode);
  const libraryRec = hasValidParams(libCell) && !isUntestedBorrowedNotes(libCell.notes)
    ? {
        power: powerScaleToPercent(libCell.laser_max_power),
        feedRate: Math.round(Number(libCell.feed_rate)),
        source: "library",
      }
    : null;

  if (saveTarget === "library") {
    return libraryRec || empty;
  }

  if (registeredMachine && (registeredMachine.id || registeredMachine.display_name)) {
    const direct = findMachineMaterialEntry(registeredMachine, materialName, aliases, thicknessKey, mode);
    if (direct?.entry && hasValidParams(direct.entry)) {
      return {
        power: powerScaleToPercent(direct.entry.laser_max_power),
        feedRate: Math.round(Number(direct.entry.feed_rate)),
        source: "machine",
      };
    }
    if (mode === "photo") {
      const rasterHit = findMachineMaterialEntry(registeredMachine, materialName, aliases, thicknessKey, "raster");
      if (rasterHit?.entry && hasValidParams(rasterHit.entry)) {
        return {
          power: powerScaleToPercent(rasterHit.entry.laser_max_power),
          feedRate: Math.round(Number(rasterHit.entry.feed_rate)),
          source: "machine_fallback",
        };
      }
    }
  }

  return libraryRec || empty;
}

/**
 * 滑杆吸附纯函数：
 * - 仅在 `pointerActive` 为真（鼠标或触屏拖动）且存在有效且在 `[min, max]` 范围内的 `recommended` 时生效；
 * - 键盘、读屏或脚本直写（`pointerActive = false`）原样返回，逐格调节不受吸附干扰。
 */
export function snapSliderValue(
  rawValue,
  { recommended = null, snapRadius = 0, pointerActive = false, min = 0, max = 100 } = {},
) {
  const num = Number(rawValue);
  if (!Number.isFinite(num)) return min;
  if (!pointerActive) return num;
  if (recommended == null || !Number.isFinite(Number(recommended))) return num;
  const rec = Number(recommended);
  const radius = Number(snapRadius);
  if (!(radius > 0)) return num;
  if (rec < min || rec > max) return num;
  if (Math.abs(num - rec) <= radius) return rec;
  return num;
}

/** 把数值映射到 0~100 轨道百分比（超出范围时视觉夹紧到两端，真实数值另行照实显示）。 */
export function sliderPercent(value, min, max) {
  const span = max - min;
  if (!Number.isFinite(span) || span <= 0) return 0;
  const num = Number(value);
  if (!Number.isFinite(num)) return 0;
  const clamped = Math.min(max, Math.max(min, num));
  return ((clamped - min) / span) * 100;
}

/** 夹紧原生 range 输入值到 [min, max]，避免超范围数值导致原生轨道异常。 */
export function clampSliderInputValue(value, min, max) {
  const num = Number(value);
  if (!Number.isFinite(num)) return min;
  return Math.min(max, Math.max(min, num));
}

/** 判断当前值是否与推荐值重合（允许极小浮点误差，兼容小数功率如 77.7%）。 */
export function isAtRecommended(value, recommended) {
  if (recommended == null) return false;
  const v = Number(value);
  const r = Number(recommended);
  if (!Number.isFinite(v) || !Number.isFinite(r)) return false;
  return Math.abs(v - r) <= 0.05;
}

/** 根据触屏水平坐标与轨道边界，换算步长对齐后的滑杆值。 */
export function valueFromClientX(clientX, rect, { min = 0, max = 100, step = 1 } = {}) {
  if (!rect || !(rect.width > 0)) return min;
  const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
  const raw = min + ratio * (max - min);
  const s = Number(step);
  if (!Number.isFinite(s) || s <= 0) return Math.min(max, Math.max(min, raw));
  const steps = Math.round((raw - min) / s);
  const decimals = String(s).includes(".") ? String(s).split(".")[1].length : 0;
  const snapped = min + steps * s;
  const rounded = decimals > 0 ? Number(snapped.toFixed(decimals)) : Math.round(snapped);
  return Math.min(max, Math.max(min, rounded));
}

/**
 * 判别触屏手势意图：
 * - 位移未超过死区前保持 `"pending"`；
 * - 明确横向移动（`|dx| > |dy| * 1.1`）才锁为 `"slide"` 改动滑杆；
 * - 其余（含竖向与斜竖向滑页面）一律判为 `"scroll"`，放行滚动且不改滑杆值。
 */
export function classifyTouchGesture(dx, dy, threshold = 8) {
  const adx = Math.abs(Number(dx) || 0);
  const ady = Math.abs(Number(dy) || 0);
  if (adx < threshold && ady < threshold) return "pending";
  if (adx > ady * 1.1) return "slide";
  return "scroll";
}

/** 推荐值文字靠边防溢出对齐方式。 */
export function markerEdgeAlign(pct) {
  if (pct <= 14) return "start";
  if (pct >= 86) return "end";
  return "center";
}
