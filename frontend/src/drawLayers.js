/**
 * 创作画板多图层单任务（先雕后切 + 气泵 M7/M8/M9）纯逻辑（技术书 r95 / r96，S3）：
 * - 固定三层顺序：图片雕刻 (`image`) → 线条雕刻 (`engrave`) → 切割 (`cut`)；
 * - 位图只能放图片雕刻层，切割层与线条雕刻层只接受矢量元素；
 * - 气泵能力完全以固件握手三态（`present` / `absent` / `unknown`）为准，无手动放行；
 * - 没有任何元素归层时不传 `layers`，旧单一刻法请求逐字节不变。
 */

import { normalizeAirAssistCapability } from "./deviceConnection.js";
import {
  drawConnectionPayload,
  drawIsCut,
  drawSizeValue,
  normalizeDrawVectorStyle,
} from "./drawConnection.js";
import { isDrawReferenceElement } from "./drawReference.js";
import {
  fillSettingsPayload,
  fillSettingsSignature,
  normalizeFillSettings,
  rasterScanPayload,
  rasterScanSignature,
} from "./fillOptions.js";
import { isVectorImageElement } from "./svgImport.js";
import { MANUAL_LIMITS } from "./workbenchParams.js";

export const DRAW_LAYER_KINDS = Object.freeze(["image", "engrave", "cut"]);

export const DRAW_LAYER_SPECS = Object.freeze([
  {
    kind: "image",
    label: "图片雕刻",
    shortLabel: "图片",
    assignLabel: "放入图片雕刻",
    defaultAir: false,
  },
  {
    kind: "engrave",
    label: "线条雕刻",
    shortLabel: "线条",
    assignLabel: "放入线条雕刻",
    defaultAir: false,
  },
  {
    kind: "cut",
    label: "切割",
    shortLabel: "切割",
    assignLabel: "放入切割",
    defaultAir: true,
  },
]);

export const UNASSIGNED_ELEMENTS_NOTICE = "这些元素没放进任何图层，不会雕刻";
export const SURFACE_CUT_DISABLED_REASON = "表面通用材料只支持雕刻，不支持切割";

function createEmptyLayerEntry() {
  return {
    elementIds: [],
    power: null,
    feed: null,
    passes: null,
    air: null,
  };
}

export function createEmptyDrawLayersState() {
  return {
    image: createEmptyLayerEntry(),
    engrave: createEmptyLayerEntry(),
    cut: createEmptyLayerEntry(),
  };
}

function normalizeOptionalParam(raw) {
  if (raw === null || raw === undefined) return null;
  return String(raw);
}

export function normalizeDrawLayersState(raw) {
  const empty = createEmptyDrawLayersState();
  if (!raw || typeof raw !== "object") return empty;
  const seen = new Set();
  for (const kind of DRAW_LAYER_KINDS) {
    const src = raw[kind];
    if (!src || typeof src !== "object") continue;
    const ids = [];
    if (Array.isArray(src.elementIds)) {
      for (const item of src.elementIds) {
        const id = typeof item === "string" ? item.trim() : "";
        if (id && id.length <= 128 && !seen.has(id)) {
          seen.add(id);
          ids.push(id);
        }
      }
    }
    empty[kind] = {
      elementIds: ids,
      power: normalizeOptionalParam(src.power),
      feed: normalizeOptionalParam(src.feed),
      passes: normalizeOptionalParam(src.passes),
      air: typeof src.air === "boolean" ? src.air : null,
    };
  }
  return empty;
}

/** 序列化图层状态供随画布保存；完全为空且无参数覆盖时返回 null，保持旧存档字节不变。 */
export function serializeDrawLayersState(layersState) {
  const norm = normalizeDrawLayersState(layersState);
  let hasAny = false;
  const out = {};
  for (const kind of DRAW_LAYER_KINDS) {
    const item = norm[kind];
    const hasEntry =
      item.elementIds.length > 0
      || item.power !== null
      || item.feed !== null
      || item.passes !== null
      || item.air !== null;
    if (hasEntry) hasAny = true;
    out[kind] = item;
  }
  return hasAny ? out : null;
}

/** 是否为参与激光加工的有效画布元素（排除已删除与摄像头参考底图）。 */
export function isLaserCanvasElement(el) {
  return Boolean(
    el
    && !el.isDeleted
    && typeof el.id === "string"
    && el.id.trim()
    && !isDrawReferenceElement(el),
  );
}

/** 是否为位图元素（带 `moss_vector` 的导入 SVG / DXF 属于矢量，不算位图）。 */
export function isBitmapDrawElement(el) {
  return Boolean(isLaserCanvasElement(el) && el.type === "image" && !isVectorImageElement(el));
}

/** 线条雕刻层可用的 `vector_style`（切割由独立切割层承担，不传 `"cut"`）。 */
export function resolveEngraveLayerVectorStyle(rawVectorStyle) {
  return normalizeDrawVectorStyle(rawVectorStyle) === "fill" ? "fill" : "outline";
}

/** 每行只读刻法说明。 */
export function layerModeReadonlyLabel(kind, { engraveVectorStyle = "outline" } = {}) {
  if (kind === "image") return "逐行刻";
  if (kind === "engrave") {
    return resolveEngraveLayerVectorStyle(engraveVectorStyle) === "fill" ? "涂满" : "只描边";
  }
  return "切穿，先里后外";
}

/**
 * 按固件气泵三态能力计算界面开关状态与禁用原因：
 * - `present`：可开关，显示对应指令（`M8` / `M7`）；
 * - `absent`：禁用，原因“这台机器没有气泵引脚”；
 * - `unknown`：禁用，原因“固件未报告气泵”。
 */
export function resolveAirAssistToggleView(rawCapability) {
  const cap = normalizeAirAssistCapability(rawCapability);
  if (cap.state === "present") {
    return {
      state: "present",
      command: cap.command,
      canEnable: true,
      disabledReason: "",
      badgeText: `气泵可用（${cap.command}）`,
    };
  }
  if (cap.state === "absent") {
    return {
      state: "absent",
      command: null,
      canEnable: false,
      disabledReason: "这台机器没有气泵引脚",
      badgeText: "这台机器没有气泵引脚",
    };
  }
  return {
    state: "unknown",
    command: null,
    canEnable: false,
    disabledReason: "固件未报告气泵",
    badgeText: "固件未报告气泵",
  };
}

/** 计算单层实际生效的气泵布尔值：仅 `present` 允许开启（切割默认开、雕刻默认关），其余一律为 `false`。 */
export function effectiveLayerAir(kind, explicitAir, rawCapability) {
  const view = resolveAirAssistToggleView(rawCapability);
  if (!view.canEnable) return false;
  if (typeof explicitAir === "boolean") return explicitAir;
  return kind === "cut";
}

/** 根据当前画布选区计算三个“放入…”按钮与“移出图层”按钮的可用性及禁用原因。 */
export function resolveLayerAssignmentButtons(
  elements,
  selectedIds,
  layersState = null,
  { surfaceOnlyMaterial = false } = {},
) {
  const activeMap = new Map();
  for (const el of Array.isArray(elements) ? elements : []) {
    if (isLaserCanvasElement(el)) activeMap.set(el.id, el);
  }
  const selected = (Array.isArray(selectedIds) ? selectedIds : [])
    .map((id) => activeMap.get(id))
    .filter(Boolean);
  const selectedCount = selected.length;
  const hasBitmap = selected.some(isBitmapDrawElement);
  const norm = normalizeDrawLayersState(layersState);
  const assignedSet = new Set([
    ...norm.image.elementIds,
    ...norm.engrave.elementIds,
    ...norm.cut.elementIds,
  ]);
  const hasAssignedInSelection = selected.some(
    (el) => assignedSet.has(el.id) || (el.containerId && assignedSet.has(el.containerId)),
  );

  if (selectedCount === 0) {
    const emptyReason = "请先在画布上选中图形";
    return {
      selectedCount: 0,
      hasBitmap: false,
      hasAssignedInSelection: false,
      disableNotice: surfaceOnlyMaterial ? SURFACE_CUT_DISABLED_REASON : "",
      image: { disabled: true, reason: emptyReason },
      engrave: { disabled: true, reason: emptyReason },
      cut: { disabled: true, reason: surfaceOnlyMaterial ? SURFACE_CUT_DISABLED_REASON : emptyReason },
      unassign: { disabled: true, reason: emptyReason },
    };
  }

  const disableNotice = hasBitmap && surfaceOnlyMaterial
    ? `选中的图形里有图片（只能放入图片雕刻层）；${SURFACE_CUT_DISABLED_REASON}`
    : hasBitmap
      ? "选中的图形里有图片：图片只能放入图片雕刻层"
      : surfaceOnlyMaterial
        ? SURFACE_CUT_DISABLED_REASON
        : "";
  const cutDisabled = hasBitmap || surfaceOnlyMaterial;
  const cutReason = hasBitmap
    ? "切割层只收线条图形，图片只能放入图片雕刻层"
    : surfaceOnlyMaterial
      ? SURFACE_CUT_DISABLED_REASON
      : "";

  return {
    selectedCount,
    hasBitmap,
    hasAssignedInSelection,
    disableNotice,
    image: { disabled: false, reason: "" },
    engrave: {
      disabled: hasBitmap,
      reason: hasBitmap ? "图片只能放入图片雕刻层" : "",
    },
    cut: {
      disabled: cutDisabled,
      reason: cutReason,
    },
    unassign: {
      disabled: !hasAssignedInSelection,
      reason: hasAssignedInSelection ? "" : "选中的图形尚未放入任何图层",
    },
  };
}

/** 把选中的有效画布元素归入目标图层（自动从其他层移出；位图禁入 `engrave` / `cut`，纯表面材料禁入 `cut`）。 */
export function assignElementsToDrawLayer(
  layersState,
  elements,
  selectedIds,
  targetKind,
  { surfaceOnlyMaterial = false } = {},
) {
  if (!DRAW_LAYER_KINDS.includes(targetKind)) {
    return { state: normalizeDrawLayersState(layersState), error: `未知图层类型 ${targetKind}` };
  }
  if (targetKind === "cut" && surfaceOnlyMaterial) {
    return { state: normalizeDrawLayersState(layersState), error: SURFACE_CUT_DISABLED_REASON };
  }
  const activeMap = new Map();
  for (const el of Array.isArray(elements) ? elements : []) {
    if (isLaserCanvasElement(el)) activeMap.set(el.id, el);
  }
  const chosen = [];
  const chosenSet = new Set();
  for (const rawId of Array.isArray(selectedIds) ? selectedIds : []) {
    const el = activeMap.get(rawId);
    if (el && !chosenSet.has(el.id)) {
      chosenSet.add(el.id);
      chosen.push(el);
    }
  }
  if (chosen.length === 0) {
    return { state: normalizeDrawLayersState(layersState), error: "请先在画布上选中要放入图层的图形" };
  }
  if ((targetKind === "engrave" || targetKind === "cut") && chosen.some(isBitmapDrawElement)) {
    const reason = targetKind === "cut"
      ? "切割层只收线条图形，图片只能放入图片雕刻层"
      : "图片只能放入图片雕刻层，不能放进线条雕刻层";
    return { state: normalizeDrawLayersState(layersState), error: reason };
  }
  const next = normalizeDrawLayersState(layersState);
  for (const kind of DRAW_LAYER_KINDS) {
    next[kind] = {
      ...next[kind],
      elementIds: next[kind].elementIds.filter((id) => !chosenSet.has(id)),
    };
  }
  next[targetKind] = {
    ...next[targetKind],
    elementIds: [...next[targetKind].elementIds, ...chosen.map((el) => el.id)],
  };
  return { state: next, assignedCount: chosen.length, error: "" };
}

/** 将指定元素 ID 从所有图层移出。 */
export function removeElementsFromDrawLayers(layersState, idsToRemove, elements = []) {
  const removeSet = new Set((Array.isArray(idsToRemove) ? idsToRemove : []).filter(Boolean));
  // 若选中的容器上有未单独选中的绑定文字且绑定文字显式在同一层，也一并移出
  for (const el of Array.isArray(elements) ? elements : []) {
    if (el?.containerId && removeSet.has(el.containerId) && el.id) {
      removeSet.add(el.id);
    }
  }
  const norm = normalizeDrawLayersState(layersState);
  if (removeSet.size === 0) return norm;
  let changed = false;
  const next = { ...norm };
  for (const kind of DRAW_LAYER_KINDS) {
    const filtered = norm[kind].elementIds.filter((id) => !removeSet.has(id));
    if (filtered.length !== norm[kind].elementIds.length) {
      changed = true;
      next[kind] = { ...norm[kind], elementIds: filtered };
    }
  }
  return changed ? next : norm;
}

export function clearDrawLayerElements(layersState, kind) {
  const norm = normalizeDrawLayersState(layersState);
  if (!DRAW_LAYER_KINDS.includes(kind) || norm[kind].elementIds.length === 0) return norm;
  return {
    ...norm,
    [kind]: { ...norm[kind], elementIds: [] },
  };
}

/**
 * 画布元素删除或变化时同步清理已不存在的元素归属：
 * 若没有任何变化，原样返回同一对象引用，避免 Excalidraw 平移缩放时触发多余重渲染。
 */
export function pruneDeletedLayerElements(layersState, elements) {
  if (!layersState || typeof layersState !== "object") return createEmptyDrawLayersState();
  const liveMap = new Map();
  for (const el of Array.isArray(elements) ? elements : []) {
    if (isLaserCanvasElement(el)) liveMap.set(el.id, el);
  }
  let changed = false;
  const next = {};
  for (const kind of DRAW_LAYER_KINDS) {
    const entry = layersState[kind] || createEmptyLayerEntry();
    const currentIds = Array.isArray(entry.elementIds) ? entry.elementIds : [];
    const filtered = currentIds.filter((id) => {
      const el = liveMap.get(id);
      if (!el) return false;
      if ((kind === "engrave" || kind === "cut") && isBitmapDrawElement(el)) return false;
      return true;
    });
    if (filtered.length !== currentIds.length) {
      changed = true;
      next[kind] = { ...entry, elementIds: filtered };
    } else {
      next[kind] = entry;
    }
  }
  return changed ? next : layersState;
}

/**
 * 解析当前画布在各层中的有效元素（含未单独归层时跟随容器 `containerId` 的绑定文字，与后端 `partition_explicit_layers` 完全一致），
 * 以及是否存在未归层元素。
 */
export function resolveDrawLayersMembership(layersState, elements) {
  const norm = normalizeDrawLayersState(layersState);
  const activeLaser = (Array.isArray(elements) ? elements : []).filter(isLaserCanvasElement);
  const explicitLayerOfId = new Map();
  for (const kind of DRAW_LAYER_KINDS) {
    for (const id of norm[kind].elementIds) {
      explicitLayerOfId.set(id, kind);
    }
  }

  const members = { image: [], engrave: [], cut: [] };
  const unassigned = [];
  for (const el of activeLaser) {
    const direct = explicitLayerOfId.get(el.id);
    const inherited = !direct && el.containerId ? explicitLayerOfId.get(el.containerId) : undefined;
    const target = direct || inherited || null;
    if (target && members[target]) {
      if ((target === "engrave" || target === "cut") && isBitmapDrawElement(el)) {
        unassigned.push(el);
      } else {
        members[target].push(el);
      }
    } else {
      unassigned.push(el);
    }
  }

  const totalAssigned = members.image.length + members.engrave.length + members.cut.length;
  const hasAssignedLayers = totalAssigned > 0;
  return {
    activeLaserElements: activeLaser,
    members,
    counts: {
      image: members.image.length,
      engrave: members.engrave.length,
      cut: members.cut.length,
    },
    totalAssigned,
    hasAssignedLayers,
    assignedElements: [...members.image, ...members.engrave, ...members.cut],
    unassignedElements: unassigned,
    unassignedCount: unassigned.length,
    unassignedNotice: hasAssignedLayers && unassigned.length > 0 ? UNASSIGNED_ELEMENTS_NOTICE : "",
  };
}

export function hasLayerManualOverride(layerEntry) {
  if (!layerEntry || typeof layerEntry !== "object") return false;
  return (
    (layerEntry.power !== null && layerEntry.power !== undefined)
    || (layerEntry.feed !== null && layerEntry.feed !== undefined)
    || (layerEntry.passes !== null && layerEntry.passes !== undefined)
  );
}

/** 清空指定图层的手动功率 / 速度 / 遍数覆盖，恢复跟随材料推荐（保留成员列表与气泵设置）。 */
export function resetDrawLayerParams(layersState, kind) {
  const norm = normalizeDrawLayersState(layersState);
  if (!DRAW_LAYER_KINDS.includes(kind) || !hasLayerManualOverride(norm[kind])) return norm;
  return {
    ...norm,
    [kind]: {
      ...norm[kind],
      power: null,
      feed: null,
      passes: null,
    },
  };
}

export function resolveLayerRecommendation(kind, layerRecs = {}) {
  const rec = layerRecs?.[kind];
  if (!rec?.hasRec) {
    return {
      powerPct: null,
      feedMpm: null,
      passes: null,
      hasRec: false,
    };
  }
  const powerPct = Number.isFinite(Number(rec.powerPct)) && Number(rec.powerPct) > 0
    ? Number(rec.powerPct)
    : null;
  const feedMpm = Number.isFinite(Number(rec.feedMpm)) && Number(rec.feedMpm) > 0
    ? Math.round(Number(rec.feedMpm))
    : null;
  const passes = Number.isFinite(Number(rec.passes)) && Number(rec.passes) >= 1
    ? Math.max(1, Math.min(MANUAL_LIMITS.passes.max, Math.round(Number(rec.passes))))
    : 1;
  const complete = powerPct != null && feedMpm != null;
  return {
    powerPct,
    feedMpm,
    passes: complete ? passes : null,
    hasRec: complete,
  };
}

/** 计算单行输入框当前显示值（`null` 跟随材料推荐，无推荐时留空不捏造兜底值，用户改动后保留输入原文以便即时越界提示）。 */
export function resolveLayerParamInputs(layerEntry, rec) {
  const hasRec = Boolean(rec?.hasRec);
  return {
    power: layerEntry?.power === null || layerEntry?.power === undefined
      ? (hasRec && rec.powerPct != null ? String(rec.powerPct) : "")
      : String(layerEntry.power),
    feed: layerEntry?.feed === null || layerEntry?.feed === undefined
      ? (hasRec && rec.feedMpm != null ? String(rec.feedMpm) : "")
      : String(layerEntry.feed),
    passes: layerEntry?.passes === null || layerEntry?.passes === undefined
      ? (hasRec && rec.passes != null ? String(rec.passes) : "")
      : String(layerEntry.passes),
  };
}

/** 校验单层参数范围（功率 1–100%、速度 100–6000 整数、遍数 1–5 整数），供输入即时提示与提交门禁共用。 */
export function validateLayerParams(layerEntry, rec) {
  const inputs = resolveLayerParamInputs(layerEntry, rec);
  if (!rec?.hasRec && !hasLayerManualOverride(layerEntry)) {
    return {
      valid: false,
      inputs,
      power: null,
      feed: null,
      passes: null,
      errors: { power: "", feed: "", passes: "" },
      firstError: "没有推荐参数，请先手动填写功率、速度与遍数",
    };
  }
  const errors = { power: "", feed: "", passes: "" };

  const powerRaw = inputs.power.trim();
  const power = powerRaw === "" ? NaN : Number(powerRaw);
  if (!Number.isFinite(power) || power < MANUAL_LIMITS.power.min || power > MANUAL_LIMITS.power.max) {
    errors.power = "功率要在 1 ~ 100% 之间";
  }

  const feedRaw = inputs.feed.trim();
  const feed = feedRaw === "" ? NaN : Number(feedRaw);
  if (!Number.isInteger(feed) || feed < MANUAL_LIMITS.feed.min || feed > MANUAL_LIMITS.feed.max) {
    errors.feed = "速度要是 100 ~ 6000 mm/min 的整数";
  }

  const passesRaw = inputs.passes.trim();
  const passes = passesRaw === "" ? NaN : Number(passesRaw);
  if (!Number.isInteger(passes) || passes < MANUAL_LIMITS.passes.min || passes > MANUAL_LIMITS.passes.max) {
    errors.passes = "遍数要是 1 ~ 5 的整数";
  }

  const firstError = errors.power || errors.feed || errors.passes || "";
  return {
    valid: !firstError,
    inputs,
    power: errors.power ? null : power,
    feed: errors.feed ? null : feed,
    passes: errors.passes ? null : passes,
    errors,
    firstError,
  };
}

function rotatePoint(px, py, cx, cy, angle) {
  if (!angle) return [px, py];
  const cos = Math.cos(angle);
  const sin = Math.sin(angle);
  const dx = px - cx;
  const dy = py - cy;
  return [cx + dx * cos - dy * sin, cy + dx * sin + dy * cos];
}

/** 仅导入图形按图片加工且尺寸留空时取消主图留白。图片层的独立导出仍用 raster_frame。 */
export function drawImageFrame(elements, mode, form, rasterLayerElements = null) {
  if (!form || drawSizeValue(form.width_mm) || drawSizeValue(form.height_mm)) return null;
  const visible = (el) => isLaserCanvasElement(el) && Number(el.opacity ?? 100) > 0;
  const imported = (el) => visible(el) && isVectorImageElement(el);
  if (Array.isArray(rasterLayerElements)) {
    if (!rasterLayerElements.some(imported)) return null;
  } else {
    if (!elements.some(imported)) return null;
    if (mode === "vector" && !elements.some((el) => visible(el) && isBitmapDrawElement(el))) return null;
  }
  // SVG 的元素框在导入时已包含描边外缘（strokeMargins），不再额外扩边。
  return computeDrawElementsBounds(elements.filter(isLaserCanvasElement));
}

/** 计算一组 Excalidraw 元素在画板坐标系下的紧致外框 `{ x, y, width, height }`，供图片层 `raster_frame` 对齐。 */
export function computeDrawElementsBounds(elements) {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;

  for (const el of Array.isArray(elements) ? elements : []) {
    if (!el || el.isDeleted) continue;
    const x = Number(el.x) || 0;
    const y = Number(el.y) || 0;
    const angle = Number(el.angle) || 0;

    if (Array.isArray(el.points) && el.points.length > 0) {
      const rawPts = el.points.map((pt) => [x + (Number(pt?.[0]) || 0), y + (Number(pt?.[1]) || 0)]);
      let pMinX = Infinity;
      let pMinY = Infinity;
      let pMaxX = -Infinity;
      let pMaxY = -Infinity;
      for (const [px, py] of rawPts) {
        pMinX = Math.min(pMinX, px);
        pMinY = Math.min(pMinY, py);
        pMaxX = Math.max(pMaxX, px);
        pMaxY = Math.max(pMaxY, py);
      }
      const cx = (pMinX + pMaxX) / 2;
      const cy = (pMinY + pMaxY) / 2;
      for (const [px, py] of rawPts) {
        const [rx, ry] = rotatePoint(px, py, cx, cy, angle);
        minX = Math.min(minX, rx);
        minY = Math.min(minY, ry);
        maxX = Math.max(maxX, rx);
        maxY = Math.max(maxY, ry);
      }
      continue;
    }

    const rawW = Number(el.width) || 0;
    const rawH = Number(el.height) || 0;
    const x0 = rawW >= 0 ? x : x + rawW;
    const y0 = rawH >= 0 ? y : y + rawH;
    const w = Math.abs(rawW);
    const h = Math.abs(rawH);
    const cx = x0 + w / 2;
    const cy = y0 + h / 2;
    for (const [px, py] of [
      [x0, y0],
      [x0 + w, y0],
      [x0 + w, y0 + h],
      [x0, y0 + h],
    ]) {
      const [rx, ry] = rotatePoint(px, py, cx, cy, angle);
      minX = Math.min(minX, rx);
      minY = Math.min(minY, ry);
      maxX = Math.max(maxX, rx);
      maxY = Math.max(maxY, ry);
    }
  }

  if (!Number.isFinite(minX) || !Number.isFinite(minY) || !Number.isFinite(maxX) || !Number.isFinite(maxY)) {
    return null;
  }
  return {
    x: minX,
    y: minY,
    width: Math.max(maxX - minX, 1),
    height: Math.max(maxY - minY, 1),
  };
}

/** 计算多图层状态对预览过期判定的签名；未启用图层时返回空串，保持单模式原签名不变。 */
export function drawLayersSignature(
  layersState,
  elements,
  { layerRecs = {}, airCapability = null, engraveVectorStyle = "outline" } = {},
) {
  const membership = resolveDrawLayersMembership(layersState, elements);
  if (!membership.hasAssignedLayers) return "";
  const norm = normalizeDrawLayersState(layersState);
  const style = resolveEngraveLayerVectorStyle(engraveVectorStyle);
  const items = [];
  for (const kind of DRAW_LAYER_KINDS) {
    const members = membership.members[kind];
    if (members.length === 0) continue;
    const rec = resolveLayerRecommendation(kind, layerRecs);
    const inputs = resolveLayerParamInputs(norm[kind], rec);
    const air = effectiveLayerAir(kind, norm[kind].air, airCapability);
    const rawPixel = layerRecs?.[kind]?.pixelSizeMm ?? rec?.pixelSizeMm;
    const pixelSizeMm = rawPixel != null && Number.isFinite(Number(rawPixel)) && Number(rawPixel) > 0
      ? Number(rawPixel)
      : null;
    items.push({
      kind,
      ids: members.map((el) => el.id),
      style: kind === "engrave" ? style : "",
      power: inputs.power.trim(),
      feed: inputs.feed.trim(),
      passes: inputs.passes.trim(),
      ...(pixelSizeMm != null ? { pixelSizeMm } : {}),
      air,
    });
  }
  return JSON.stringify(items);
}

export const CUT_MATERIAL_SETTING_KEYS = Object.freeze([
  "kerfMm",
  "tabMode",
  "tabCount",
  "tabSpacingMm",
  "tabWidthMm",
  "tabsSkipInner",
  "leadInMm",
  "leadOutMm",
  "leadAngleDeg",
  "overcutMm",
]);

export const SCAN_MATERIAL_SETTING_KEYS = Object.freeze([
  "bidirectional",
  "overscanAuto",
  "overscanMm",
]);

function isUntouchedDefaultCutSettings(fillSettings, materialApplied) {
  if (Array.isArray(materialApplied) && materialApplied.some((k) => CUT_MATERIAL_SETTING_KEYS.includes(k))) {
    return false;
  }
  const s = normalizeFillSettings(fillSettings);
  return (
    (Number(s.kerfMm) || 0) === 0
    && s.tabMode === "off"
    && (Number(s.leadInMm) || 0) === 0
    && (Number(s.leadOutMm) || 0) === 0
    && (Number(s.overcutMm) || 0) === 0
  );
}

/** 矢量填充设置里是否已经包含扫描设置（没有矢量填充、或选了沿轮廓填时都不包含，图片层要另给一份）。 */
export function fillPanelShowsScan(fillSettings, hasVectorFill) {
  return hasVectorFill && fillSettings?.grouping !== "contour";
}

/**
 * 多图层场景组装 `fill_options` / `path_options` / `cut_options`：
 * - 有矢量填充层时走完整填充（沿轮廓填不带扫描设置，同场的图片层仍要用，另行并入）；仅有图片层 + 切割 / 矢量轮廓层时并入 `rasterScanPayload`，避免图片层丢失双向偏移与过扫描；
 * - 用户未改默认切割设置且当前未套用材料库切割项时省略 `cut_options`，交由后端回退材料库切缝补偿等值，不写死 0 覆盖。
 */
export function drawLayersFillPayload(
  fillSettings,
  { hasImageLayer = false, hasEngraveLayer = false, hasCutLayer = false, engraveStyle = "outline", materialApplied = null } = {},
) {
  const hasVectorFill = hasEngraveLayer && engraveStyle === "fill";
  if (hasEngraveLayer || hasCutLayer) {
    const base = fillSettingsPayload(fillSettings, {
      withFill: hasVectorFill,
      withCut: hasCutLayer,
    });
    if (base.error) return base;
    if (hasCutLayer && isUntouchedDefaultCutSettings(fillSettings, materialApplied)) {
      delete base.cut_options;
    }
    if (hasImageLayer && !fillPanelShowsScan(fillSettings, hasVectorFill)) {
      const scan = rasterScanPayload(fillSettings);
      if (scan.error) return scan;
      return { ...base, fill_options: { ...base.fill_options, ...scan.fill_options } };
    }
    return base;
  }
  if (hasImageLayer) {
    return rasterScanPayload(fillSettings);
  }
  return {};
}

/** 多图层场景下影响刀路的填充 / 扫描 / 切割设置签名（与 `drawLayersFillPayload` 口径一致）。 */
export function drawLayersFillSignature(
  fillSettings,
  { hasImageLayer = false, hasEngraveLayer = false, hasCutLayer = false, engraveStyle = "outline" } = {},
) {
  const hasVectorFill = hasEngraveLayer && engraveStyle === "fill";
  if (hasEngraveLayer || hasCutLayer) {
    const base = fillSettingsSignature(fillSettings, {
      withFill: hasVectorFill,
      withCut: hasCutLayer,
    });
    return hasImageLayer && !fillPanelShowsScan(fillSettings, hasVectorFill) ? `${base}|${rasterScanSignature(fillSettings)}` : base;
  }
  if (hasImageLayer) {
    return rasterScanSignature(fillSettings);
  }
  return "";
}

/**
 * 把多图层各层推荐结果合并成单一推荐条目交给 `applyRecommendationLayer`：
 * 保留图片 / 矢量填充层的 `fill_options` 与切割层的 `cut_options`，避免多图层丢失材料库切缝与过扫描。
 */
export function composeLayeredMaterialRecommendation({ layerRecs = {}, counts = {}, engraveLayerStyle = "outline" } = {}) {
  const hasImage = (counts?.image || 0) > 0;
  const hasEngrave = (counts?.engrave || 0) > 0;
  const hasCut = (counts?.cut || 0) > 0;
  if (!hasImage && !hasEngrave && !hasCut) return null;
  const hasVectorFill = hasEngrave && engraveLayerStyle === "fill";
  const isObj = (v) => Boolean(v) && typeof v === "object" && !Array.isArray(v);
  const imageRaw = isObj(layerRecs?.image?.rawRec) ? layerRecs.image.rawRec : null;
  const engraveRaw = isObj(layerRecs?.engrave?.rawRec) ? layerRecs.engrave.rawRec : null;
  const cutRaw = isObj(layerRecs?.cut?.rawRec) ? layerRecs.cut.rawRec : null;
  const imageFill = hasImage && isObj(imageRaw?.fill_options) ? imageRaw.fill_options : null;
  const engraveFill = hasVectorFill && isObj(engraveRaw?.fill_options) ? engraveRaw.fill_options : null;
  const fill_options = engraveFill && imageFill
    ? { ...imageFill, ...engraveFill }
    : (engraveFill || imageFill || null);
  const cut_options = hasCut && isObj(cutRaw?.cut_options) ? cutRaw.cut_options : null;
  const primary =
    (cut_options && !fill_options && cutRaw)
    || (hasCut && !hasVectorFill && !hasImage && cutRaw)
    || (hasVectorFill && engraveRaw)
    || (hasImage && imageRaw)
    || (hasEngrave && engraveRaw)
    || (hasCut && cutRaw)
    || null;
  if (!primary || !primary.material) return null;
  return {
    ...primary,
    fill_options,
    cut_options,
  };
}

/**
 * 构造 `POST /api/draw/preview` 请求体：
 * - 无任何元素归层（`!membership.hasAssignedLayers`）：保持原单一刻法请求体逐字节不变（不含 `layers`）；
 * - 有元素归层：构造显式 `layers` 请求体（去掉顶层互斥的 `mode` / `vector_style` / `laser_mode` / `manual_params` / `selected_element_ids`），
 *   按 `image → engrave → cut` 填入 `element_ids`、功率 %、速度 mm/min、遍数与气泵开关，图片层附带 `raster_image_data_url` 与 `raster_frame`。
 */
export function buildDrawPreviewRequest({
  form,
  mode,
  drawMode = mode,
  effectiveVectorStyle,
  maxWidthMm = 100,
  maxHeightMm = 100,
  imageDataUrl,
  imageFile = null,
  imageFrame = null,
  scene,
  elements = [],
  layersState = null,
  layerRecs = {},
  airCapability = null,
  rasterImageDataUrl = null,
  rasterImageFile = null,
  rasterFrame = null,
  imagePayload = {},
  fillPayload = {},
  fillSettings = null,
  materialApplied = null,
  motionPayload = {},
  selection = [],
  manualParams = null,
}) {
  const membership = resolveDrawLayersMembership(layersState, elements);
  const imageSourceField = (typeof imageFile === "string" && imageFile.trim())
    ? { image_file: imageFile.trim() }
    : { image_data_url: imageDataUrl };
  if (imageFrame) imageSourceField.image_frame = imageFrame;
  if (!membership.hasAssignedLayers) {
    const payload = {
      ...imageSourceField,
      scene_json: scene,
      material: form.material,
      thickness_mm: Number(form.thickness_mm) || 3.0,
      width_mm: drawSizeValue(form.width_mm),
      height_mm: drawSizeValue(form.height_mm),
      work_area_width_mm: maxWidthMm,
      work_area_height_mm: maxHeightMm,
      mode: drawMode,
      ...(drawMode === "vector" ? { vector_style: effectiveVectorStyle } : {}),
      ...(drawIsCut(drawMode, effectiveVectorStyle) ? { laser_mode: "cut" } : {}),
      ...imagePayload,
      ...fillPayload,
      ...motionPayload,
      ...(selection.length ? { selected_element_ids: selection } : {}),
      ...drawConnectionPayload(form),
      ...(manualParams ? { manual_params: manualParams } : {}),
    };
    if (drawMode === "outline") {
      const simplifyRaw = String(form.vector_simplify_factor ?? "").trim();
      payload.vector_simplify_factor = simplifyRaw === "" ? 3 : Number(simplifyRaw);
    }
    return { payload, layered: false, unassignedNotice: "" };
  }

  const norm = normalizeDrawLayersState(layersState);
  const engraveStyle = resolveEngraveLayerVectorStyle(effectiveVectorStyle ?? form?.vector_style);
  const items = [];
  for (const spec of DRAW_LAYER_SPECS) {
    const members = membership.members[spec.kind];
    if (members.length === 0) continue;
    const rec = resolveLayerRecommendation(spec.kind, layerRecs);
    const checked = validateLayerParams(norm[spec.kind], rec);
    if (!checked.valid) {
      return { error: `${spec.label}层参数有误：${checked.firstError}` };
    }
    if (
      (spec.kind === "engrave" || spec.kind === "cut")
      && members.some(isBitmapDrawElement)
    ) {
      return { error: `${spec.label}层不能包含位图元素，位图只能放入图片雕刻层` };
    }
    items.push({
      kind: spec.kind,
      element_ids: members.map((el) => el.id),
      ...(spec.kind === "engrave" ? { vector_style: engraveStyle } : {}),
      power_percent: checked.power,
      feed_rate: checked.feed,
      passes: checked.passes,
      air: effectiveLayerAir(spec.kind, norm[spec.kind].air, airCapability),
    });
  }

  const hasImageLayer = membership.members.image.length > 0;
  const hasEngraveLayer = membership.members.engrave.length > 0;
  const hasCutLayer = membership.members.cut.length > 0;

  const hasRasterFile = typeof rasterImageFile === "string" && rasterImageFile.trim().length > 0;
  const hasRasterDataUrl = typeof rasterImageDataUrl === "string" && rasterImageDataUrl.length > 0;
  if (hasImageLayer) {
    if (!hasRasterFile && !hasRasterDataUrl) {
      return { error: "图片雕刻层缺少导出的位图数据" };
    }
    if (
      !rasterFrame
      || !Number.isFinite(rasterFrame.x)
      || !Number.isFinite(rasterFrame.y)
      || !(rasterFrame.width > 0)
      || !(rasterFrame.height > 0)
    ) {
      return { error: "图片雕刻层缺少有效的排版范围 raster_frame" };
    }
  }

  const resolvedLayerFill = fillSettings
    ? drawLayersFillPayload(fillSettings, {
        hasImageLayer,
        hasEngraveLayer,
        hasCutLayer,
        engraveStyle,
        materialApplied,
      })
    : fillPayload;
  if (resolvedLayerFill?.error) {
    return { error: resolvedLayerFill.error };
  }

  const layersObj = {
    version: 1,
    ...(hasImageLayer
      ? {
          ...(hasRasterFile
            ? { raster_image_file: rasterImageFile.trim() }
            : { raster_image_data_url: rasterImageDataUrl }),
          raster_frame: rasterFrame,
        }
      : {}),
    items,
  };

  const payload = {
    ...imageSourceField,
    scene_json: scene,
    material: form.material,
    thickness_mm: Number(form.thickness_mm) || 3.0,
    width_mm: drawSizeValue(form.width_mm),
    height_mm: drawSizeValue(form.height_mm),
    work_area_width_mm: maxWidthMm,
    work_area_height_mm: maxHeightMm,
    ...(hasImageLayer ? imagePayload : {}),
    ...resolvedLayerFill,
    ...motionPayload,
    ...drawConnectionPayload(form),
    layers: layersObj,
  };

  return {
    payload,
    layered: true,
    unassignedNotice: membership.unassignedNotice,
  };
}
