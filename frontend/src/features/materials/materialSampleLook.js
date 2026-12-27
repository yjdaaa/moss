/**
 * 材料详情页材质色、材质贴图归属与样例图刻痕配色集中定义。
 * - 复用 `materials/materialLook.js` 的真实贴图，不改动公共 `materialKind.js` 契约；
 * - 显式区分“命中已知材质图”与“用户自加材料（无材质图）”，避免无图材料生硬套椴木纹。
 */

import { materialLook } from "../../materials/materialLook.js";
import { materialKind } from "../../materials/materialKind.js";

const WOOD_EXPLICIT_RE = /椴木|松木|杨木|枫木|桦木|胶合板|密度板|多层板|木板|木牌|原木|合板|木|basswood|plywood|pine|wood|mdf/i;

/** 各材质的标题渐变色（tint）、底面深浅与样例图刻痕色（一处集中维护）。 */
export const MATERIAL_DETAIL_THEMES = Object.freeze({
  basswood: Object.freeze({
    tint: "#c98a3f",
    darkSurface: false,
    ink: "#3a1f0c",
    eye: "#e9c68e",
    photoMid: "#5a3516",
    photoDeep: "#2a1608",
    cutStroke: "#2a1608",
  }),
  walnut: Object.freeze({
    tint: "#7d5333",
    darkSurface: true,
    ink: "#ead6be",
    eye: "#4a2e1a",
    photoMid: "#d9bea0",
    photoDeep: "#f4e6d4",
    cutStroke: "#1b0e06",
  }),
  bamboo: Object.freeze({
    tint: "#c8a355",
    darkSurface: false,
    ink: "#3a210c",
    eye: "#e8d39f",
    photoMid: "#5b3b18",
    photoDeep: "#2b1708",
    cutStroke: "#2b1708",
  }),
  cherry: Object.freeze({
    tint: "#b86b42",
    darkSurface: false,
    ink: "#36180a",
    eye: "#e4b89a",
    photoMid: "#542714",
    photoDeep: "#281107",
    cutStroke: "#281107",
  }),
  cork: Object.freeze({
    tint: "#b98a5a",
    darkSurface: false,
    ink: "#30190a",
    eye: "#dfbd95",
    photoMid: "#522f15",
    photoDeep: "#241106",
    cutStroke: "#241106",
  }),
  cardboard: Object.freeze({
    tint: "#b58b58",
    darkSurface: false,
    ink: "#3a230f",
    eye: "#dec199",
    photoMid: "#593819",
    photoDeep: "#2a1708",
    cutStroke: "#2a1708",
  }),
  leather: Object.freeze({
    tint: "#8e5531",
    darkSurface: true,
    ink: "#edd5ba",
    eye: "#52301b",
    photoMid: "#dab998",
    photoDeep: "#f5e7d5",
    cutStroke: "#1e0d05",
  }),
  acrylic: Object.freeze({
    tint: "#6db4c8",
    darkSurface: false,
    ink: "#233440",
    eye: "#dceaf2",
    photoMid: "#445a6b",
    photoDeep: "#1c2b36",
    cutStroke: "#233440",
  }),
  anodized: Object.freeze({
    tint: "#6a6f7c",
    darkSurface: true,
    ink: "#e6eaf0",
    eye: "#2a2e36",
    photoMid: "#c7d0dc",
    photoDeep: "#f0f4fa",
    cutStroke: "#1d2026",
  }),
  steel: Object.freeze({
    tint: "#88919e",
    darkSurface: false,
    ink: "#252930",
    eye: "#d4d9e0",
    photoMid: "#474d57",
    photoDeep: "#1e2228",
    cutStroke: "#252930",
  }),
  custom: Object.freeze({
    tint: "#7e8a9c",
    darkSurface: false,
    ink: "#2b313c",
    eye: "#dfe4ec",
    photoMid: "#4d5666",
    photoDeep: "#1f2530",
    cutStroke: "#2b313c",
  }),
});

/** 判断材料名是否能匹配到真实材质贴图（非内置材质的用户自加材料返回 false）。 */
export function hasKnownMaterialTexture(name) {
  const text = String(name ?? "").trim();
  if (!text) return false;
  const kind = materialKind(text);
  if (kind !== "basswood") return true;
  return WOOD_EXPLICIT_RE.test(text);
}

/**
 * 解析材料详情页使用的视觉包（贴图、材质色、深浅面与刻痕配色）。
 * 不依赖静态图片以外的外部资源，无材质图材料回退到中性 `custom` 主题。
 */
export function resolveMaterialDetailLook(name) {
  const hasTexture = hasKnownMaterialTexture(name);
  if (!hasTexture) {
    return {
      kind: "custom",
      hasTexture: false,
      texture: "",
      swatch: "",
      ...MATERIAL_DETAIL_THEMES.custom,
    };
  }
  const base = materialLook(name);
  const theme = MATERIAL_DETAIL_THEMES[base.kind] || MATERIAL_DETAIL_THEMES.basswood;
  return {
    kind: base.kind,
    hasTexture: true,
    texture: base.texture,
    swatch: base.swatch,
    ...theme,
  };
}
