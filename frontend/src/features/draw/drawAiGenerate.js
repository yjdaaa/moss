// 创作画板「AI 生图」弹窗的纯逻辑（设计文档 docs/integration/draw-ai-design.md §2.1 / §2.2 / §2.6，DA-09）。

import { READINESS_LABELS } from "../../shared/ai/aiProviders.js";
import { DRAW_AI_CANVAS_PX_PER_MM } from "./drawAiEdit.js";
import { intervalScaleValue } from "../../shared/materials/qualityPresets.js";
import {
  isBitmapDrawElement,
  isLaserCanvasElement,
  SURFACE_CUT_DISABLED_REASON,
} from "./drawLayers.js";

/** 六类工艺预设（与后端 `CraftStylePreset` 一一对应）。 */
export const DRAW_AI_PRESETS = Object.freeze([
  { id: "line_art", label: "黑白线稿", hint: "白底粗黑线，放图片雕刻层", layer: "image", binary: true },
  { id: "cut_silhouette", label: "剪影切割", hint: "一整块实心剪影，描成轮廓放切割层", layer: "cut", binary: true },
  { id: "stamp_seal", label: "印章徽章", hint: "粗线条徽章，描成矢量放雕刻层", layer: "engrave", binary: true },
  { id: "woodcut", label: "木刻版画", hint: "排线明暗的版画风格，放图片雕刻层", layer: "image", binary: false },
  { id: "photo_engrave", label: "写实雕绘", hint: "灰度写实照片，放图片雕刻层", layer: "image", binary: false },
  { id: "simple_svg", label: "几何标牌", hint: "文本模型直接画 SVG，适合门牌、标牌", layer: "engrave", binary: false },
]);

export const DRAW_AI_LAYER_LABELS = Object.freeze({ image: "图片雕刻", engrave: "线条雕刻", cut: "切割" });
export const DRAW_AI_PROMPT_MAX = 500;
/** 落画布默认长边（mm，§2.6 用户确认）。 */
export const DRAW_AI_DEFAULT_LONG_SIDE_MM = 50;
/** 弹窗里最多并排保留几张结果（“再来一张”比较用）。 */
export const DRAW_AI_MAX_RESULTS = 4;

export function drawAiPreset(id) {
  return DRAW_AI_PRESETS.find((preset) => preset.id === id) || DRAW_AI_PRESETS[0];
}

/** 几何标牌走文本通道，其余预设走生图通道。 */
export function drawAiReadiness(status, presetId) {
  if (!status) return { ready: false, reason: "正在读取模型设置…", openSettings: false };
  const svg = presetId === "simple_svg";
  const channel = svg ? status.draw_text : status.draw_image;
  if (channel?.binding_mode === "registry_ref" && channel.readiness === "ready") {
    return { ready: true, reason: "", openSettings: false };
  }
  const missing = channel?.reason || (channel?.binding_mode === "unbound"
    ? (svg ? "未绑定 SVG 文本模型" : "未绑定生图模型")
    : READINESS_LABELS[channel?.readiness] || "模型不可用");
  return {
    ready: false,
    reason: status.can_edit ? `${missing}，请在「AI 生图」顶部模型条里选型` : `${missing}，请在电脑端的创作画板里配置`,
    openSettings: Boolean(status.can_edit),
  };
}

/** 后端失败响应 → 一句中文。 */
export function drawAiErrorMessage(res) {
  const data = res?.data || {};
  if (typeof data.result === "string" && data.result) return data.result;
  if (res?.status === 409 && data.detail?.error_code === "draw_ai_not_configured") {
    return "未绑定模型，请在画板「AI 生图」顶部模型条或「偏好设置 › 模型与密钥」里绑定";
  }
  return res?.status ? `HTTP ${res.status}` : "请求失败";
}

/**
 * 按当前图片层有效线距（材料推荐 `pixel_size_mm × line_interval_scale`，缺省 0.1 mm）
 * 换算每毫米像素数 `1 / 线距` 并夹到 1～50（G5）。
 */
export function effectiveDrawAiRasterPxPerMm({ pixelSizeMm = null, lineIntervalScale = "" } = {}) {
  const rawPx = Number(pixelSizeMm);
  const baseMm = Number.isFinite(rawPx) && rawPx > 0 ? rawPx : 0.1;
  const rawScale = intervalScaleValue(lineIntervalScale);
  const scale = Number.isFinite(rawScale) && rawScale > 0 ? rawScale : 1;
  const ppm = 1 / (baseMm * scale);
  return Math.min(50, Math.max(1, Math.round(ppm * 1000) / 1000));
}

/** 生成请求体（§2.6：长边默认 50 mm，后端再按幅面 80% 封顶）。 */
export function buildDrawAiGenerateRequest({ preset, prompt, longSideMm, workArea, rasterPxPerMm, centerline = false, requestId = "" }) {
  const body = { preset, prompt: String(prompt || "").trim() };
  if (centerline && preset === "line_art") body.centerline = true;
  const reqId = String(requestId || "").trim();
  if (reqId) body.request_id = reqId;
  const longSide = Number(longSideMm);
  if (Number.isFinite(longSide) && longSide > 0) body.target_long_side_mm = longSide;
  const w = Number(workArea?.width_mm);
  const h = Number(workArea?.height_mm);
  if (w > 0 && h > 0) body.work_area = { width_mm: w, height_mm: h };
  const ppm = Number(rasterPxPerMm);
  if (Number.isFinite(ppm) && ppm >= 1 && ppm <= 50) body.raster_px_per_mm = ppm;
  return body;
}

/** 后端建议尺寸（mm）→ 画布单位。 */
export function canvasSizeFromMm(size) {
  return {
    width: Math.max(Number(size?.width_mm) || 1, 0.25) * DRAW_AI_CANVAS_PX_PER_MM,
    height: Math.max(Number(size?.height_mm) || 1, 0.25) * DRAW_AI_CANVAS_PX_PER_MM,
  };
}

/** 新图放在现有内容右边 40 个单位（与导入 SVG 一致），空画布放原点。 */
export function drawAiPlacementOrigin(elements) {
  const live = (Array.isArray(elements) ? elements : []).filter((el) => el && !el.isDeleted);
  if (live.length === 0) return { x: 0, y: 0 };
  return {
    x: Math.max(...live.map((el) => el.x + Math.abs(el.width || 0))) + 40,
    y: Math.min(...live.map((el) => el.y)),
  };
}

/**
 * 生成结果要不要放进图层（§2.2 + G2）：
 * - 画布已分层时放进对应层；
 * - 没分层时：切割结果必须分层；矢量结果遇全局路线“转图片”必须分层（防被当位图/双线）；
 *   放下后画布同时出现位图与矢量时必须分层（防整幅退回光栅）。
 * 其余单一同类不强行分层；需要分层而画布原来没分层时，调用方先把已有图形放进默认层。
 */
export function shouldAssignDrawAiLayer({
  layered = false,
  layer,
  engraveRoute = "vector",
  existingElements = [],
} = {}) {
  if (Boolean(layered) || layer === "cut") return true;
  const newIsVector = layer === "engrave";
  const newIsBitmap = layer === "image";
  if (newIsVector && engraveRoute === "image") return true;
  const live = (Array.isArray(existingElements) ? existingElements : []).filter(isLaserCanvasElement);
  if (live.length === 0) return false;
  const hasExistingBitmap = live.some(isBitmapDrawElement);
  const hasExistingVector = live.some((el) => !isBitmapDrawElement(el));
  return (newIsBitmap && hasExistingVector) || (newIsVector && hasExistingBitmap);
}

/**
 * 规划 AI 结果落画布时的图层处理（G2 / G3）：
 * - 表面通用材料遇到切割结果时，不先改动现有分层，交由界面提示或经确认改放线条雕刻层；
 * - 未分层画布需自动开启分层时，同时给出自动分层原因（cut / route_mismatch / mixed_media）。
 */
export function planDrawAiLayerAssignment({
  layered = false,
  layer,
  engraveRoute = "vector",
  existingElements = [],
  surfaceOnlyMaterial = false,
} = {}) {
  if (layer === "cut" && surfaceOnlyMaterial) {
    return {
      needsCutFallbackConfirm: true,
      blockedReason: SURFACE_CUT_DISABLED_REASON,
      fallbackLayer: "engrave",
      assign: false,
      autoLayerReason: "",
      targetLayer: layer,
    };
  }
  const assign = shouldAssignDrawAiLayer({ layered, layer, engraveRoute, existingElements });
  let autoLayerReason = "";
  if (!layered && assign) {
    if (layer === "cut") autoLayerReason = "cut";
    else if (layer === "engrave" && engraveRoute === "image") autoLayerReason = "route_mismatch";
    else autoLayerReason = "mixed_media";
  }
  return {
    needsCutFallbackConfirm: false,
    blockedReason: "",
    fallbackLayer: "",
    assign,
    autoLayerReason,
    targetLayer: layer,
  };
}

/** 位图结果落画布的尺寸：长边取建议尺寸的长边，宽高比按实际像素（本地重调后宽高比可能变）。 */
export function drawAiBitmapSizeMm(result) {
  const size = result?.size || {};
  const long = Math.max(Number(size.width_mm) || 0, Number(size.height_mm) || 0);
  const w = Number(result?.output?.width_px);
  const h = Number(result?.output?.height_px);
  if (!(long > 0) || !(w > 0) || !(h > 0)) return size;
  return w >= h ? { width_mm: long, height_mm: (long * h) / w } : { width_mm: (long * w) / h, height_mm: long };
}
