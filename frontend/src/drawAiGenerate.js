// 创作画板「AI 生图」弹窗的纯逻辑（设计文档 docs/integration/draw-ai-design.md §2.1 / §2.2 / §2.6，DA-09）。

import { DRAW_AI_CANVAS_PX_PER_MM } from "./drawAiEdit.js";

/** 六类工艺预设（与后端 `CraftStylePreset` 一一对应）。 */
export const DRAW_AI_PRESETS = Object.freeze([
  { id: "line_art", label: "黑白线稿", hint: "白底粗黑线，放图片雕刻层", layer: "image", binary: true },
  { id: "cut_silhouette", label: "剪影切割", hint: "一整块实心剪影，描成轮廓放切割层", layer: "cut", binary: true },
  { id: "stamp_seal", label: "印章徽章", hint: "粗线条徽章，描成矢量放雕刻层", layer: "engrave", binary: true },
  { id: "woodcut", label: "木刻版画", hint: "排线明暗的版画风格，放图片雕刻层", layer: "image", binary: false },
  { id: "photo_engrave", label: "写实雕绘", hint: "灰度写实照片，放图片雕刻层", layer: "image", binary: false },
  { id: "simple_svg", label: "几何标牌", hint: "文本模型直接画 SVG，适合门牌、标牌", layer: "engrave", binary: false },
]);

export const DRAW_AI_LAYER_LABELS = Object.freeze({ image: "图片雕刻", engrave: "矢量雕刻", cut: "切割" });
export const DRAW_AI_PROMPT_MAX = 500;
/** 落画布默认长边（mm，§2.6 用户确认）。 */
export const DRAW_AI_DEFAULT_LONG_SIDE_MM = 50;
/** 弹窗里最多并排保留几张结果（“再来一张”比较用）。 */
export const DRAW_AI_MAX_RESULTS = 4;

export function drawAiPreset(id) {
  return DRAW_AI_PRESETS.find((preset) => preset.id === id) || DRAW_AI_PRESETS[0];
}

/**
 * 能不能直接生成；不能时给出原因，以及是否该切到「模型设置」页。
 * @returns {{ ready: boolean, reason: string, openSettings: boolean }}
 */
export function drawAiReadiness(status, presetId) {
  if (!status) return { ready: false, reason: "正在读取模型设置…", openSettings: false };
  const settings = status.settings || {};
  const canEdit = Boolean(status.can_edit);
  const missing = (() => {
    if (!settings.enabled) return "AI 生图还没开启";
    if (!status.has_key) return "还没填 OpenRouter 密钥";
    if (presetId === "simple_svg" && !String(settings.svg_model || "").trim()) return "还没选 SVG 文本模型";
    if (presetId !== "simple_svg" && !String(settings.image_model || "").trim()) return "还没选生图模型";
    return "";
  })();
  if (!missing) return { ready: true, reason: "", openSettings: false };
  return {
    ready: false,
    reason: canEdit ? `${missing}，请先在「模型设置」里配好` : `${missing}，请在电脑端的创作画板里配置`,
    openSettings: canEdit,
  };
}

/** 后端失败响应 → 一句中文。 */
export function drawAiErrorMessage(res) {
  const data = res?.data || {};
  if (typeof data.result === "string" && data.result) return data.result;
  return res?.status ? `HTTP ${res.status}` : "请求失败";
}

/** 生成请求体（§2.6：长边默认 50 mm，后端再按幅面 80% 封顶）。 */
export function buildDrawAiGenerateRequest({ preset, prompt, longSideMm, workArea, rasterPxPerMm, centerline = false }) {
  const body = { preset, prompt: String(prompt || "").trim() };
  if (centerline && preset === "line_art") body.centerline = true;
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
 * 生成结果要不要放进图层（§2.2）：画布已分层时放进对应层；没分层时只有切割结果必须分层（切割只能靠切割层），
 * 图片雕刻与矢量雕刻结果照单一刻法刻，不强行分层——否则之后画的图形都会变成“未归层、不雕刻”。
 * 需要分层而画布原来没分层时，调用方先把已有图形放进默认层。
 */
export function shouldAssignDrawAiLayer({ layered, layer }) {
  return Boolean(layered) || layer === "cut";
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
