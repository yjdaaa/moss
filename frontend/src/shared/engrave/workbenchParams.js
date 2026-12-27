import { freezeLaunchedDesign, isRepeatDesign } from "../job/repeatSendGuard.js";
// n73（2026-11-08 用户决定）：工作台“这次自定义功率和速度”。只影响这一次生成的刀路，不写回材料库；
// 范围与后端 `manual_params` 校验一致（功率 1~100%、速度 100~6000 mm/min、遍数 1~5）。
// 2026-11-11 增补：文字刻法映射（对齐后端 `text_fill`）、图片尺寸/算法校验、左侧参数改动后的预览过期判定与开刻前确认文案。
// 2026-11-16（技术书 r41）：图片行间距倍数（质量预设“快速 / 均衡 / 精细”用，见 qualityPresets.js）。
// 2026-11-17（技术书 r45）：雕刻路线（矢量 / 转图片）进文字签名，图片扫描设置进图片签名。

import { normalizeEngraveRoute } from "./engraveRoute.js";
import { settingsFromWorkflowInput } from "../materials/fillOptions.js";
import { estopTargetArgs, estopTargetFromDescription } from "../job/globalEstop.js";
import { extractUploadedAirAssistNotice } from "./jobSummaryView.js";
import { formatDryRunConfirmNotice } from "../device/laserBenchPrompt.js";
import { linkCheckTarget } from "../device/linkCheck.js";
import { formatParamSourceLabel } from "../materials/machineMaterials.js";
import { normalizeNumericThickness } from "../materials/materialSelectState.js";
import { intervalScaleValue } from "../materials/qualityPresets.js";
import { parseGrblStatusReport } from "../lib/grblStatus.js";

export const MANUAL_LIMITS = {
  power: { min: 1, max: 100 },
  feed: { min: 100, max: 6000 },
  passes: { min: 1, max: 5 },
};

export const IMAGE_DIMENSION_LIMIT_MM = 1000;

export const TEXT_STYLE_OPTIONS = [
  { value: "outline", label: "轮廓描边" },
  { value: "fill", label: "实心填充（矢量密排线）" },
  { value: "hatch", label: "排线填充（线距更宽、更快）" },
  { value: "cut", label: "外框切割" },
];

export const TEXT_ORIGIN_OPTIONS = [
  { value: "center", label: "木牌中心" },
  { value: "lower_left", label: "左下角" },
];

export const IMAGE_ENGRAVING_MODE_OPTIONS = [
  { value: "raster", label: "位图逐行扫描（照片 / 灰度）" },
  { value: "outline", label: "矢量轮廓描边（黑白 Logo / 线稿）" },
];

// 2026-11-16（技术书 r38）对齐 LightBurn Image Mode；值与后端 `laser_core::image_job::TONE_MODES` 一致。
export const IMAGE_MODE_OPTIONS = [
  { value: "auto", label: "自动识别" },
  { value: "dither", label: "照片灰度抖动" },
  { value: "threshold", label: "清晰黑白线条" },
  { value: "jarvis", label: "Jarvis 抖动（照片推荐）" },
  { value: "stucki", label: "Stucki 抖动" },
  { value: "atkinson", label: "Atkinson 抖动" },
  { value: "ordered", label: "有序抖动（大面积色块）" },
  { value: "halftone", label: "网点（可调网格与角度）" },
  { value: "newsprint", label: "报纸网点" },
  { value: "sketch", label: "素描（只刻边缘）" },
  { value: "grayscale", label: "灰度变功率（二极管）" },
];

/** 图片高级项的空白初值；值均为输入框原始字符串 / 勾选状态。 */
export const DEFAULT_IMAGE_EXTRAS = {
  negative: false,
  passThrough: false,
  dotWidthMm: "",
  halftoneCellMm: "",
  halftoneAngleDeg: "",
  grayMinPowerPercent: "",
  // 行间距 = 材料推荐线距 × 倍数；留空 = 1（均衡）
  intervalScale: "",
  // 中间调伽马（融合技术书 r107）：留空 = 1 不改；大于 1 中间调更深、多出光
  midtoneGamma: "",
};

/** 行间距倍数范围，与后端 `line_interval_scale` 一致。 */
export const IMAGE_INTERVAL_SCALE_LIMITS = { min: 0.5, max: 3 };

/** 界面“中间调”滑块常用范围（0.5 ~ 2），校验与提交区间对齐后端与 MCP（0.4 ~ 2.5，C1-6）。 */
export const IMAGE_MIDTONE_LIMITS = { min: 0.5, max: 2, step: 0.05 };
export const IMAGE_MIDTONE_VALID_LIMITS = { min: 0.4, max: 2.5 };

/** 中间调输入框原始值 → 数值；留空为 1（不改）。 */
export function midtoneGammaValue(raw) {
  const trimmed = String(raw ?? "").trim();
  if (!trimmed) return 1;
  const val = Number(trimmed);
  return Number.isFinite(val) ? Math.round(val * 1000) / 1000 : NaN;
}

function clampMidtoneSliderValue(val) {
  return Math.min(IMAGE_MIDTONE_LIMITS.max, Math.max(IMAGE_MIDTONE_LIMITS.min, val));
}

function normalizeMachineMidtoneGamma(raw) {
  if (raw === "" || raw === null || raw === undefined || typeof raw === "boolean") return null;
  const val = Number(raw);
  if (!Number.isFinite(val) || val < IMAGE_MIDTONE_VALID_LIMITS.min || val > IMAGE_MIDTONE_VALID_LIMITS.max) {
    return null;
  }
  return Math.round(val * 1000) / 1000;
}

/**
 * 解析图片「中间调」滑块的显示值、来源、是否提交 `midtone_gamma` 及预览签名片段（r111 / C1-6）：
 * - 校验区间与后端 / MCP 一致（0.4 ~ 2.5），滑块位置夹紧在 0.5 ~ 2.0，超出滑块范围时仍显示并提交实际值；
 * - 用户没动过滑块（`midtoneTouched=false` 且未传非 1 显式值）：不提交 `midtone_gamma`（让机器 `photo` 中间调生效），
 *   显示位置与说明按 `machineMidtoneGamma`（无则 1）；无机器值时签名片段为空，保持旧签名不变。
 * - 用户动过滑块（`midtoneTouched=true`，包括拖回 1）：始终提交显式 `midtone_gamma`，签名随之变化。
 */
export function resolveImageMidtone({
  midtoneGamma = "",
  midtoneTouched = false,
  machineMidtoneGamma = null,
} = {}) {
  const machineVal = normalizeMachineMidtoneGamma(machineMidtoneGamma);
  const rawTrimmed = String(midtoneGamma ?? "").trim();
  const touched = Boolean(midtoneTouched);
  const rangeError = `中间调要在 ${IMAGE_MIDTONE_VALID_LIMITS.min} ~ ${IMAGE_MIDTONE_VALID_LIMITS.max} 之间（留空为 1，不调整）`;

  if (touched) {
    const val = midtoneGammaValue(rawTrimmed);
    if (!Number.isFinite(val) || val < IMAGE_MIDTONE_VALID_LIMITS.min || val > IMAGE_MIDTONE_VALID_LIMITS.max) {
      return {
        error: rangeError,
        source: "user",
        displayValue: val,
        sliderValue: 1,
        shouldSubmit: true,
        submitValue: null,
        signatureToken: `g${rawTrimmed}`,
      };
    }
    return {
      source: "user",
      displayValue: val,
      sliderValue: clampMidtoneSliderValue(val),
      shouldSubmit: true,
      submitValue: val,
      signatureToken: `g${val}`,
    };
  }

  if (rawTrimmed !== "") {
    const val = midtoneGammaValue(rawTrimmed);
    if (!Number.isFinite(val) || val < IMAGE_MIDTONE_VALID_LIMITS.min || val > IMAGE_MIDTONE_VALID_LIMITS.max) {
      return {
        error: rangeError,
        source: "user",
        displayValue: val,
        sliderValue: 1,
        shouldSubmit: false,
        submitValue: null,
        signatureToken: `g${rawTrimmed}`,
      };
    }
    if (val !== 1) {
      return {
        source: "user",
        displayValue: val,
        sliderValue: clampMidtoneSliderValue(val),
        shouldSubmit: true,
        submitValue: val,
        signatureToken: `g${val}`,
      };
    }
  }

  if (machineVal !== null) {
    return {
      source: "machine",
      displayValue: machineVal,
      sliderValue: clampMidtoneSliderValue(machineVal),
      shouldSubmit: false,
      submitValue: null,
      signatureToken: `mg${machineVal}`,
    };
  }

  return {
    source: "default",
    displayValue: 1,
    sliderValue: 1,
    shouldSubmit: false,
    submitValue: null,
    signatureToken: "",
  };
}

/** 中间调滑块旁的说明文字；未手动改动且存在机器实测值时标“这台机器实测”。 */
export function midtoneLabel(raw, { midtoneTouched = false, machineMidtoneGamma = null } = {}) {
  const state = resolveImageMidtone({ midtoneGamma: raw, midtoneTouched, machineMidtoneGamma });
  const val = state.displayValue;
  if (!Number.isFinite(val)) return "?";
  const base = val === 1 ? "1.00 · 不调整" : `${val.toFixed(2)} · ${val > 1 ? "更深" : "更浅"}`;
  return state.source === "machine" ? `${base} · 这台机器实测` : base;
}

/** 图片“高级设置”折叠时的一行摘要：转换方式、行间距倍数与打开的开关。 */
export function imageAdvancedSummary(imageMode, extras = {}, { midtoneTouched = false, machineMidtoneGamma = null } = {}) {
  const label = IMAGE_MODE_OPTIONS.find((opt) => opt.value === normalizeImageMode(imageMode))?.label || "自动识别";
  const parts = [label.replace(/（.*）$/, "")];
  const scale = intervalScaleValue(extras.intervalScale);
  if (extras.passThrough) parts.push("直通");
  else parts.push(`行间距 ×${Number.isFinite(scale) ? scale : "?"}`);
  if (extras.negative) parts.push("反相");
  if (String(extras.dotWidthMm ?? "").trim() && Number(extras.dotWidthMm) > 0) parts.push(`点宽 ${extras.dotWidthMm} mm`);
  const midtone = resolveImageMidtone({
    midtoneGamma: extras.midtoneGamma,
    midtoneTouched: Boolean(midtoneTouched || extras.midtoneTouched),
    machineMidtoneGamma,
  });
  if (midtone.source === "machine" && Number.isFinite(midtone.displayValue)) {
    parts.push(
      midtone.displayValue === 1
        ? "中间调 1.00（这台机器实测）"
        : `中间调${midtone.displayValue > 1 ? "更深" : "更浅"} ${midtone.displayValue.toFixed(2)}（这台机器实测）`,
    );
  } else if (midtone.source === "user" && Number.isFinite(midtone.displayValue)) {
    parts.push(
      midtone.displayValue === 1
        ? "中间调 1.00（不调整）"
        : `中间调${midtone.displayValue > 1 ? "更深" : "更浅"} ${midtone.displayValue.toFixed(2)}`,
    );
  }
  return parts.join(" · ");
}

/** 当前转换方式需要显示哪些专属输入。 */
export function imageModeFields(imageMode) {
  return {
    halftone: imageMode === "halftone",
    grayscale: imageMode === "grayscale",
  };
}

export function normalizeImageMode(imageMode) {
  return IMAGE_MODE_OPTIONS.some((opt) => opt.value === imageMode) ? imageMode : "auto";
}

/** 高级项 → 请求字段；只带当前模式相关、且用户填写过的字段，填错返回 { error }。 */
function imageExtrasPayload(imageMode, extras = {}, { midtoneTouched = false } = {}) {
  const payload = {};
  const fields = imageModeFields(imageMode);
  const parse = (raw, check, message) => {
    const trimmed = String(raw ?? "").trim();
    if (!trimmed) return { empty: true };
    const val = Number(trimmed);
    if (!Number.isFinite(val) || !check(val)) return { error: message };
    return { value: Math.round(val * 1000) / 1000 };
  };
  if (extras.negative) payload.negative = true;
  if (extras.passThrough) {
    payload.pass_through = true;
  } else {
    // 行间距倍数：为 1 时不提交（与以前的请求完全相同）；直通模式按原图像素出行，不用倍数
    const scale = intervalScaleValue(extras.intervalScale);
    if (!Number.isFinite(scale) || scale < IMAGE_INTERVAL_SCALE_LIMITS.min || scale > IMAGE_INTERVAL_SCALE_LIMITS.max) {
      return { error: "行间距倍数要在 0.5 ~ 3 之间（留空为 1）" };
    }
    if (scale !== 1) payload.line_interval_scale = Math.round(scale * 1000) / 1000;
  }
  const dot = parse(extras.dotWidthMm, (v) => v >= 0 && v < 1, "点宽补偿要是 0 ~ 1 mm 的数字，且须小于行间距（留空不补偿）");
  if (dot.error) return { error: dot.error };
  if (!dot.empty && dot.value > 0) payload.dot_width_mm = dot.value;
  // 中间调（r111）：用户没动过滑块时不提交（让机器 photo 中间调生效）；动过滑块（含拖回 1）就提交显式值
  const midtone = resolveImageMidtone({
    midtoneGamma: extras.midtoneGamma,
    midtoneTouched: Boolean(midtoneTouched || extras.midtoneTouched),
  });
  if (midtone.error) return { error: midtone.error };
  if (midtone.shouldSubmit && midtone.submitValue !== null) {
    payload.midtone_gamma = midtone.submitValue;
  }
  if (fields.halftone) {
    const cell = parse(extras.halftoneCellMm, (v) => v > 0 && v <= 10, "网点网格要是大于 0、不超过 10 mm 的数字（留空自动）");
    if (cell.error) return { error: cell.error };
    if (!cell.empty) payload.halftone_cell_mm = cell.value;
    const angle = parse(extras.halftoneAngleDeg, (v) => v >= -90 && v <= 90, "网点角度要在 -90 ~ 90 度之间（留空为 45°）");
    if (angle.error) return { error: angle.error };
    if (!angle.empty) payload.halftone_angle_deg = angle.value;
  }
  if (fields.grayscale) {
    const min = parse(extras.grayMinPowerPercent, (v) => v >= 0 && v < 100, "灰度最小功率要在 0 ~ 100% 之间，且小于本次功率（留空为 0）");
    if (min.error) return { error: min.error };
    if (!min.empty) payload.gray_min_power_percent = min.value;
  }
  return payload;
}

const TEXT_FILL_LABELS = {
  outline: "轮廓描边",
  fill: "实心填充",
  hatch: "排线填充",
};

/** 归一化文字刻法（兼容旧版本存储值 `raster` -> `fill`），返回后端生成与材料库推荐所需的真实字段。 */
export function resolveTextStyle(rawStyle) {
  const normalized = rawStyle === "raster" ? "fill" : rawStyle;
  switch (normalized) {
    case "fill":
      return { style: "fill", label: "实心填充（矢量密排线）", laserMode: "engrave", engravingMode: "raster", textFill: "fill" };
    case "hatch":
      return { style: "hatch", label: "排线填充（线距更宽、更快）", laserMode: "engrave", engravingMode: "outline", textFill: "hatch" };
    case "cut":
      return { style: "cut", label: "外框切割", laserMode: "cut", engravingMode: "cut", textFill: "outline" };
    case "outline":
    default:
      return { style: "outline", label: "轮廓描边", laserMode: "engrave", engravingMode: "outline", textFill: "outline" };
  }
}

/** 根据当前左侧选中的加工内容，计算查询 `/api/ui/material-recommendation` 所需的模式参数。 */
export function materialRecommendationModes({ activeTool, textStyle, imageEngravingMode = "raster" }) {
  if (activeTool === "image") {
    return {
      laserMode: "engrave",
      engravingMode: imageEngravingMode === "outline" ? "outline" : "raster",
    };
  }
  const spec = resolveTextStyle(textStyle);
  return {
    laserMode: spec.laserMode,
    engravingMode: spec.laserMode === "cut" ? null : spec.engravingMode,
  };
}

/**
 * 构造工作台 `/api/ui/material-recommendation` 查询参数（r111）：
 * 附带当前连接目标 `target`（命中已登记机器时按“这台机器实测 → 通用库”叠加并返回 `param_source`），
 * 图片位图扫描另带 `purpose=photo` 以获取机器 `photo` 参数与 `midtone_gamma`。
 */
export function buildMaterialRecommendationQuery({
  material,
  thickness,
  activeTool = "text",
  textStyle = "outline",
  imageEngravingMode = "raster",
  target = "",
  connectionForm = null,
} = {}) {
  const recMode = materialRecommendationModes({ activeTool, textStyle, imageEngravingMode });
  const numericThickness = normalizeNumericThickness(thickness, "3");
  const query = new URLSearchParams({
    material: String(material ?? ""),
    thickness_mm: numericThickness,
    laser_mode: recMode.laserMode,
  });
  if (recMode.engravingMode) {
    query.set("engraving_mode", recMode.engravingMode);
  }
  if (activeTool === "image" && imageEngravingMode !== "outline") {
    query.set("purpose", "photo");
  }
  const resolvedTarget = String(target ?? "").trim() || (connectionForm ? linkCheckTarget(connectionForm) : "");
  if (resolvedTarget) {
    query.set("target", resolvedTarget);
  }
  return query;
}

/**
 * 图片预览可选尺寸、算法与高级项（反相、直通、点宽补偿、网点网格 / 角度、灰度最小功率）
 * -> `/api/workflow` preview 字段；留空不传，填错返回 `{ error }`。
 */
export function imageParamsPayload({
  widthMm = "",
  heightMm = "",
  imageMode = "auto",
  extras = {},
  midtoneTouched = false,
  maxWidthMm = IMAGE_DIMENSION_LIMIT_MM,
  maxHeightMm = IMAGE_DIMENSION_LIMIT_MM,
} = {}) {
  const mode = normalizeImageMode(imageMode);
  const payload = { image_mode: mode };
  const extra = imageExtrasPayload(mode, extras, { midtoneTouched });
  if (extra.error) return { error: extra.error };
  Object.assign(payload, extra);
  const limitW = Number(maxWidthMm) > 0 ? Number(maxWidthMm) : IMAGE_DIMENSION_LIMIT_MM;
  const limitH = Number(maxHeightMm) > 0 ? Number(maxHeightMm) : IMAGE_DIMENSION_LIMIT_MM;
  const parseDim = (raw, label, limit) => {
    const trimmed = String(raw ?? "").trim();
    if (!trimmed) return { empty: true };
    const val = Number(trimmed);
    if (!Number.isFinite(val) || val <= 0 || val > limit) {
      return { error: `${label}要是大于 0、不超过 ${limit} mm 的数字（留空则自动推算）` };
    }
    return { value: Math.round(val * 100) / 100 };
  };
  const w = parseDim(widthMm, "成品宽度", limitW);
  if (w.error) return { error: w.error };
  if (!w.empty) payload.width_mm = w.value;

  const h = parseDim(heightMm, "成品高度", limitH);
  if (h.error) return { error: h.error };
  if (!h.empty) payload.height_mm = h.value;

  return payload;
}

/** 自定义参数 → 生成请求里的 `manual_params`；没开自定义返回 null，填错返回 { error }。 */
export function manualParamsPayload({ enabled, powerPercent, feedRate, passes }) {
  if (!enabled) return null;
  const power = Number(powerPercent);
  const feed = Number(feedRate);
  const count = Number(passes);
  if (!Number.isFinite(power) || power < MANUAL_LIMITS.power.min || power > MANUAL_LIMITS.power.max) {
    return { error: "功率要在 1 ~ 100% 之间" };
  }
  if (!Number.isInteger(feed) || feed < MANUAL_LIMITS.feed.min || feed > MANUAL_LIMITS.feed.max) {
    return { error: "速度要是 100 ~ 6000 mm/min 的整数" };
  }
  if (!Number.isInteger(count) || count < MANUAL_LIMITS.passes.min || count > MANUAL_LIMITS.passes.max) {
    return { error: "遍数要是 1 ~ 5 的整数" };
  }
  return { power_percent: power, feed_rate: feed, passes: count };
}

/** 提取预览产物 `artifacts.param_source` 展示信息（仅非手填、非反馈重生成时显示机器/通用来源标签）。 */
export function workflowParamSourceInfo(workflow) {
  if (!workflow || workflow.regenerated_from || workflow.input?.manual_params) return null;
  const ps = workflow?.artifacts?.param_source;
  if (!ps || typeof ps !== "object") return null;
  if (ps.kind === "machine") {
    return {
      kind: "machine",
      label: formatParamSourceLabel(ps),
      machineName: String(ps.machine_name ?? "").trim(),
    };
  }
  if (ps.kind === "library") {
    return {
      kind: "library",
      label: "通用推荐",
      machineName: "",
    };
  }
  return null;
}

/** 提取图片预览产物 `artifacts.midtone_gamma_source` 的来源说明（默认 1 不占行）。 */
export function workflowMidtoneNote(workflow) {
  const src = workflow?.artifacts?.midtone_gamma_source;
  const gamma = Number(workflow?.artifacts?.midtone_gamma);
  if (!Number.isFinite(gamma) || gamma <= 0) return "";
  if (src === "machine") return `中间调 ${gamma.toFixed(2)}（这台机器实测）`;
  if (src === "request") return `中间调 ${gamma.toFixed(2)}（手动调整）`;
  return "";
}

/** 任务记录里这次实际用的参数，一行文字；没有参数返回空串。 */
export function actualParamsText(workflow, { includeSource = true } = {}) {
  const params = workflow?.artifacts?.actual_params;
  const power = Number(params?.laser_max_power);
  const feed = Number(params?.feed_rate);
  if (!Number.isFinite(power) || !Number.isFinite(feed)) return "";
  const scale = Number(params?.power_scale) > 0 ? Number(params.power_scale) : 1000;
  const passes = Number(params?.passes) || 1;
  const ps = workflow?.artifacts?.param_source;
  const source = workflow?.regenerated_from
    ? "反馈调参"
    : workflow?.input?.manual_params
      ? "本次自定义"
      : ps?.kind === "machine"
        ? formatParamSourceLabel(ps)
        : ps?.kind === "library"
          ? "通用推荐"
          : "材料库推荐";
  const percent = Number((power * 100 / scale).toFixed(3));
  const base = includeSource
    ? `功率 ${percent}% · ${Math.round(feed)} mm/min · ${passes} 遍（${source}）`
    : `功率 ${percent}% · ${Math.round(feed)} mm/min · ${passes} 遍`;
  const fillLabel = TEXT_FILL_LABELS[workflow?.artifacts?.text_fill];
  const withFill = fillLabel ? `${fillLabel} · ${base}` : base;
  const cutParams = workflow?.artifacts?.border_cut_params;
  const cutPower = Number(cutParams?.laser_max_power);
  const cutFeed = Number(cutParams?.feed_rate);
  if (Number.isFinite(cutPower) && Number.isFinite(cutFeed)) {
    const cutScale = Number(cutParams?.power_scale) > 0 ? Number(cutParams.power_scale) : 1000;
    const cutPct = Number((cutPower * 100 / cutScale).toFixed(3));
    const cutPasses = Number(cutParams?.passes) || 1;
    return `${withFill} · 外框切割 ${cutPct}% / ${Math.round(cutFeed)} mm/min × ${cutPasses} 遍`;
  }
  return withFill;
}

/**
 * 计算左侧所有会影响加工刀路的输入签名。
 * 生成预览时记下签名；之后用户只要改了文字、字高、刻法、起点、图片、尺寸、材料、厚度或自定义参数，
 * 当前签名就会变化，用于标记旧预览已过期并拦截误下发上一轮旧刀路。
 */
export function workbenchInputSignature({
  activeTool = "text",
  textContent = "",
  fontSizeMm = 12,
  textStyle = "outline",
  textOrigin = "center",
  fillSignature = "",
  engraveRoute = "vector",
  uploadedImagePath = "",
  imageWidthMm = "",
  imageHeightMm = "",
  imageMode = "auto",
  imageEngravingMode = "raster",
  imageOrigin = "",
  imageExtras = DEFAULT_IMAGE_EXTRAS,
  midtoneTouched = false,
  machineMidtoneGamma = null,
  scanSignature = "",
  uploadedGcodePath = "",
  selectedMaterial = "",
  selectedThickness = "",
  customParams = false,
  customPower = "",
  customFeed = "",
  customPasses = "",
  presetParams = "",
  pixelSizeMm = null,
  workArea = "",
  textBorder = null,
  targetKey = "",
} = {}) {
  const effectiveWorkArea = workArea && workArea !== "100x100" ? { workArea } : {};
  const parsedPixelSize = Number(pixelSizeMm);
  const effectivePixelSize =
    activeTool !== "gcode" && pixelSizeMm != null && Number.isFinite(parsedPixelSize) && parsedPixelSize > 0
      ? { pixelSizeMm: parsedPixelSize }
      : {};
  const base = {
    tool: activeTool,
    material: String(selectedMaterial || ""),
    thickness: String(selectedThickness || ""),
    manual:
      activeTool !== "gcode" && Boolean(customParams)
        ? `${String(customPower).trim()}/${String(customFeed).trim()}/${String(customPasses).trim()}`
        : activeTool !== "gcode" && presetParams
          ? `preset:${presetParams}`
          : "preset",
    ...effectivePixelSize,
    ...(targetKey ? { targetKey: String(targetKey) } : {}),
  };
  if (activeTool === "text") {
    return JSON.stringify({
      ...base,
      text: String(textContent || "").trim(),
      fontSizeMm: Number(fontSizeMm) || 0,
      // 外框 / 铭牌（2026-11-26）：没加外框时不写入，旧签名不变
      ...(textBorder?.shape && textBorder.shape !== "none"
        ? {
            border: `${textBorder.shape}/${textBorder.double ? "double" : "single"}/${String(textBorder.boardWidthMm ?? "").trim()}/${
              textBorder.shape === "circle" ? "" : String(textBorder.boardHeightMm ?? "").trim()
            }${textBorder.cutBorder ? "/cut" : ""}`,
          }
        : {}),
      textStyle: resolveTextStyle(textStyle).style,
      textOrigin: textOrigin === "lower_left" ? "lower_left" : "center",
      fill: String(fillSignature || ""),
      // 雕刻路线是全局开关，工作台不随请求发送；切换后旧预览必须作废
      route: normalizeEngraveRoute(engraveRoute),
      ...effectiveWorkArea,
    });
  }
  if (activeTool === "image") {
    return JSON.stringify({
      ...base,
      image: String(uploadedImagePath || ""),
      widthMm: String(imageWidthMm || "").trim(),
      heightMm: String(imageHeightMm || "").trim(),
      imageMode: normalizeImageMode(imageMode),
      ...(imageEngravingMode === "outline" ? { engravingMode: "outline" } : {}),
      ...(imageOrigin === "center" ? { imageOrigin: "center" } : {}),
      // 反相、直通、点宽补偿与当前模式的专属项（隐藏的其他模式输入不影响签名）
      extras: imageExtrasSignature(normalizeImageMode(imageMode), imageExtras, {
        midtoneTouched: imageEngravingMode === "outline" ? false : Boolean(midtoneTouched || imageExtras?.midtoneTouched),
        machineMidtoneGamma: imageEngravingMode === "outline" ? null : machineMidtoneGamma,
      }),
      // 过扫描、双向扫描、扫描偏移与机器加速度（随请求发 fill_options 扫描子集）
      scan: String(scanSignature || ""),
      ...effectiveWorkArea,
    });
  }
  if (activeTool === "gcode") {
    return JSON.stringify({
      tool: "gcode",
      gcode: String(uploadedGcodePath || ""),
      material: String(selectedMaterial || ""),
      thickness: String(selectedThickness || ""),
    });
  }
  return JSON.stringify(base);
}

function imageExtrasSignature(imageMode, extras = {}, { midtoneTouched = false, machineMidtoneGamma = null } = {}) {
  const fields = imageModeFields(imageMode);
  const text = (value) => String(value ?? "").trim();
  const midtone = resolveImageMidtone({
    midtoneGamma: extras.midtoneGamma,
    midtoneTouched: Boolean(midtoneTouched || extras.midtoneTouched),
    machineMidtoneGamma,
  });
  return [
    extras.negative ? "neg" : "",
    extras.passThrough ? "pass" : "",
    text(extras.dotWidthMm),
    extras.passThrough ? "" : `x${intervalScaleValue(extras.intervalScale)}`,
    fields.halftone ? `${text(extras.halftoneCellMm)}@${text(extras.halftoneAngleDeg)}` : "",
    fields.grayscale ? text(extras.grayMinPowerPercent) : "",
    // r111：没动过滑块且无机器实测值时签名片段为空，旧签名保持不变；有机器值或动过滑块（含拖回 1）随之变化
    ...(midtone.signatureToken ? [midtone.signatureToken] : []),
  ].join("|");
}

/** 判断已生成的预览相对当前左侧表单是否已过期。 */
export function isWorkbenchPreviewStale(previewSignature, currentSignature) {
  if (!previewSignature) return false;
  return previewSignature !== currentSignature;
}

/** 按反馈实际采用的参数回填自定义表单，并按这些输入保存预览签名。 */
export function workbenchFeedbackInputs(workflow, inputs) {
  if (!workflow?.regenerated_from || inputs.activeTool === "gcode") return null;
  if (workflow.feedback_origin?.target_stage === "border_cut") return null;
  const actual = workflow.artifacts?.actual_params;
  const scale = Number(actual?.power_scale) > 0 ? Number(actual.power_scale) : 1000;
  const power = Number(actual?.laser_max_power) * 100 / scale;
  const feed = Number(actual?.feed_rate);
  const passes = Number(actual?.passes ?? 1);
  if (![power, feed, passes].every(Number.isFinite) || power <= 0 || feed <= 0 || passes <= 0) return null;
  // 旧建议也要如实显示。若功率低于手动范围，下一次生成由表单的现有校验明示。
  const fields = { customParams: true, customPower: String(power), customFeed: String(feed), customPasses: String(passes) };
  return { ...fields, signature: workbenchInputSignature({ ...inputs, ...fields }) };
}

/**
 * 工作台采用派生任务（调参反馈 / 两点对位）前的门禁校验：
 * 必须匹配当前任务且原预览未过期；通过时沿用原 `previewSignature`，不得用当前新输入给旧快照盖章。
 */
export function checkDerivedWorkbenchAdoption({
  workflow,
  currentWorkflowId,
  currentWorkflow,
  previewSignature,
  previewStale,
  label = "派生预览",
}) {
  if (!workflow?.workflow_id) return { ok: false, reason: `${label}记录无效` };
  const parentId = workflow.regenerated_from || workflow.registered_from || "";
  const expectedParent = workflow.registered_from && currentWorkflow?.registration
    ? currentWorkflow.registered_from || currentWorkflow.workflow_id
    : currentWorkflow?.workflow_id || currentWorkflowId;
  if (parentId && expectedParent && parentId !== expectedParent) {
    return { ok: false, reason: `${label}不是当前任务生成的，已忽略` };
  }
  if (previewStale || !previewSignature) {
    return {
      ok: false,
      reason: `输入、材料或参数已改动，旧预览已过期，已拦截采用${label}；请先重新生成轨迹。`,
    };
  }
  return { ok: true, inheritedSignature: previewSignature };
}

/** 加工监视舱进度栏右侧的大白话状态文案（替代原先裸露的英文大写）。 */
export function workbenchStatusLabel(overlayStatus, phase, hasWorkflow = false, canResume = true) {
  if (overlayStatus === "preparing") return "握手与安全预检中…";
  if (overlayStatus === "running" || overlayStatus === "sending") {
    return phase === "awaiting_completion" ? "等待机器执行完成" : "正在雕刻下发";
  }
  if (overlayStatus === "completed") return "雕刻已完成";
  if (overlayStatus === "failed") return "下发未完成";
  if (overlayStatus === "cancelled") return canResume ? "已暂停取消（可续雕）" : "已取消（不可续雕）";
  return hasWorkflow ? "就绪 · 等待开刻" : "等待计算轨迹";
}

function normalizeWarningList(items) {
  if (!Array.isArray(items)) return [];
  const seen = new Set();
  const out = [];
  for (const item of items) {
    const text = typeof item === "string" ? item.trim() : "";
    if (text && !seen.has(text)) {
      seen.add(text);
      out.push(text);
    }
  }
  return out;
}

/** 提取预览产物 `artifacts.warnings` 与上传 G-code `air_assist_notice` 中的提示（如超速、固件未报告气泵）。 */
export function workbenchPreviewWarnings(workflow) {
  return normalizeWarningList([
    ...(Array.isArray(workflow?.artifacts?.warnings) ? workflow.artifacts.warnings : []),
    extractUploadedAirAssistNotice(workflow),
  ]);
}

/** 提取发送阶段后端返回的 `send_result.warnings`（软限位未开启/未知、机械坐标估算越界、气泵提示等）。 */
export function workbenchSendWarnings(sendProgress, workflow = null) {
  const sendNotice = typeof sendProgress?.air_assist_notice === "string"
    ? sendProgress.air_assist_notice
    : workflow?.send_result?.air_assist_notice || "";
  const fromProgress = normalizeWarningList([
    ...(Array.isArray(sendProgress?.warnings) ? sendProgress.warnings : []),
    sendNotice,
  ]);
  if (fromProgress.length > 0) return fromProgress;
  return normalizeWarningList([
    ...(Array.isArray(workflow?.send_result?.warnings) ? workflow.send_result.warnings : []),
    sendNotice,
  ]);
}

// 2026-11-27（N2）：复用 `twinState.js::parseGrblStatusReport` 解析控制器实时状态报告中的 `Ov:` 倍率，
// 按规范设备目标在内存里保留最近一次观测值（GRBL 并非每条状态报告都带 `Ov:`），用于监视区展示与开刻确认框风险提示。
const controllerOverridesByTarget = new Map();

function overrideTargetKey(targetOrForm) {
  if (!targetOrForm) return "";
  let target = null;
  if (typeof targetOrForm === "string") {
    target = estopTargetFromDescription(targetOrForm);
  } else if (typeof targetOrForm === "object") {
    if (targetOrForm.connection_mode === "serial" && targetOrForm.port) {
      target = estopTargetArgs(targetOrForm);
    } else if (targetOrForm.connection_mode === "network" && (targetOrForm.host || targetOrForm.network_host)) {
      target = estopTargetArgs({
        connection_mode: "network",
        network_host: targetOrForm.network_host ?? targetOrForm.host,
        network_telnet_port: targetOrForm.network_telnet_port ?? targetOrForm.telnet_port,
      });
    } else {
      target = estopTargetArgs({
        connection_mode: targetOrForm.connection_mode ?? targetOrForm.mode,
        port: targetOrForm.port ?? targetOrForm.serialPort,
        baudrate: targetOrForm.baudrate,
        network_host: targetOrForm.network_host ?? targetOrForm.host ?? targetOrForm.networkHost,
        network_telnet_port: targetOrForm.network_telnet_port ?? targetOrForm.telnet_port ?? targetOrForm.telnetPort,
      });
    }
  }
  if (!target) return "";
  if (target.connection_mode === "serial") {
    const port = /^com\d+$/i.test(target.port) ? target.port.toLowerCase() : target.port;
    return `serial:${port}@${target.baudrate}`;
  }
  const host = target.host.toLowerCase().replace(/^\[|\]$/g, "");
  return `tcp:${host}:${target.telnet_port}`;
}

function normalizeControllerOverride(ov) {
  if (!ov || typeof ov !== "object") return null;
  const feed = Number(ov.feed);
  const rapid = Number(ov.rapid);
  const spindle = Number(ov.spindle);
  if (![feed, rapid, spindle].every(Number.isFinite)) return null;
  return {
    feed: Math.round(feed),
    rapid: Math.round(rapid),
    spindle: Math.round(spindle),
  };
}

/** 从 GRBL / FluidNC 状态报告或已解析对象中提取 `{ feed, rapid, spindle }` 实时倍率；缺失返回 null。 */
export function parseControllerOverride(reportOrOv) {
  if (!reportOrOv) return null;
  if (typeof reportOrOv === "string") {
    const parsed = parseGrblStatusReport(reportOrOv);
    return normalizeControllerOverride(parsed.ov);
  }
  if (typeof reportOrOv === "object") {
    if ("ov" in reportOrOv) return normalizeControllerOverride(reportOrOv.ov);
    return normalizeControllerOverride(reportOrOv);
  }
  return null;
}

export function isControllerOverrideModified(ov) {
  const norm = parseControllerOverride(ov);
  if (!norm) return false;
  return norm.feed !== 100 || norm.rapid !== 100 || norm.spindle !== 100;
}

export function formatControllerOverrideText(ov) {
  const norm = parseControllerOverride(ov);
  if (!norm) return "";
  return `进给 ${norm.feed}% · 快移 ${norm.rapid}% · 主轴 ${norm.spindle}%`;
}

/** 控制器当前倍率非 100% 时的非阻断提示文案；全 100% 或未知时返回空串。 */
export function controllerOverrideWarning(ov) {
  const norm = parseControllerOverride(ov);
  if (!norm || !isControllerOverrideModified(norm)) return "";
  const rapidSuffix = norm.rapid !== 100 ? `（快移 ${norm.rapid}%）` : "";
  if (norm.spindle !== 100 && norm.feed !== 100) {
    return `控制器当前功率倍率为 ${norm.spindle}%、速度倍率为 ${norm.feed}%${rapidSuffix}，本次加工将按该倍率执行（如需恢复请点 100% 或软复位）`;
  }
  if (norm.spindle !== 100) {
    return `控制器当前功率倍率为 ${norm.spindle}%${rapidSuffix}，本次加工将按该倍率出光（如需恢复请复位倍率）`;
  }
  if (norm.feed !== 100) {
    return `控制器当前速度倍率为 ${norm.feed}%${rapidSuffix}，本次加工将按该倍率进给（如需恢复请复位倍率）`;
  }
  return `控制器当前快移倍率为 ${norm.rapid}%，空移速度将偏离默认（如需恢复请复位倍率）`;
}

/** 记录某台设备最近一次状态报告中的 `Ov:` 倍率；若报告不含 `Ov:` 则保持既有记录不变。 */
export function recordControllerOverride(targetOrForm, reportOrOv) {
  const key = overrideTargetKey(targetOrForm);
  const norm = parseControllerOverride(reportOrOv);
  if (!key || !norm) return null;
  controllerOverridesByTarget.set(key, norm);
  return norm;
}

export function readControllerOverride(targetOrForm) {
  const key = overrideTargetKey(targetOrForm);
  if (!key) return null;
  return controllerOverridesByTarget.get(key) || null;
}

export function clearControllerOverridesForTest() {
  controllerOverridesByTarget.clear();
}

/** 构造点击「开始雕刻」时的二次确认弹窗内容；相同物理 SHA-256 再次下发时追加防重刻烧穿提醒（有上次记录但本次 SHA 尚未冻结时明说无法比对），并透出超速、倍率非 100% 与软限位风险提示（不新增拦截）。 */
export function workbenchConfirmSendPrompt({
  workflow,
  material,
  thickness,
  targetLabel,
  dimensions,
  lastSentSha256 = "",
  forceRepeat = false,
  safetyWarning = "",
  sendWarnings = [],
  controllerOverride = null,
  dryRunStatus = null,
} = {}) {
  const design = freezeLaunchedDesign({ record: workflow });
  const sha256 = design.gcodeSha;
  const isRepeat = forceRepeat || isRepeatDesign(design, lastSentSha256);
  // 后台落盘（defer_gcode）等待超时仍拿不到 SHA-256 时无法比对，必须明说，不能静默跳过防重刻提醒
  const repeatUnknown = Boolean(!sha256 && lastSentSha256);
  const sizeLine =
    dimensions && Number.isFinite(Number(dimensions.width)) && Number.isFinite(Number(dimensions.height))
      ? `轮廓尺寸：${Number(dimensions.width).toFixed(1)} × ${Number(dimensions.height).toFixed(1)} mm`
      : "";
  const paramsLine = actualParamsText(workflow);
  const originLine = dimensions?.originNote || workflow?.artifacts?.origin_note || "";
  const origin = workflow?.registration
    ? "point2"
    : workflow?.artifacts?.origin === "lower_left"
      ? "lower_left"
      : workflow?.artifacts?.origin === "center"
        ? "center"
        : originLine.includes("中心")
          ? "center"
          : originLine
            ? "lower_left"
            : null;
  const riskWarnings = normalizeWarningList([
    ...workbenchPreviewWarnings(workflow),
    ...(Array.isArray(sendWarnings) ? sendWarnings : []),
    controllerOverrideWarning(controllerOverride),
    safetyWarning,
  ]);
  const dryRunNotice = formatDryRunConfirmNotice(dryRunStatus);
  const lines = [
    dryRunNotice,
    `目标设备：${targetLabel || "当前连接设备"}`,
    `加工材质：${material || "—"} ${thickness ? `${thickness} mm` : ""}`.trim(),
    sizeLine,
    paramsLine ? `加工参数：${paramsLine}` : "",
    originLine ? `对刀起点：${originLine}` : "",
    ...riskWarnings.map((w) => `⚠️ 风险提示：${w}`),
    "请确认我在机器旁、材料已放稳、排风已开启且佩戴护目镜。",
  ].filter(Boolean);
  if (isRepeat) {
    lines.unshift("⚠️ 注意：这份刀路与上次已下发内容完全相同！请确认已挪动材料或更换木牌，防止在原位置重复烧穿。");
  } else if (repeatUnknown) {
    lines.unshift(
      workflow?.artifacts?.gcode_materializing
        ? "⚠️ 注意：刀路仍在后台生成，还拿不到 SHA-256，无法比对是否与上次已下发的刀路相同。若刚刻过同一图案，请先确认已挪动材料或更换木牌。"
        : "⚠️ 注意：这份刀路缺少 SHA-256，无法比对是否与上次已下发的刀路相同。若刚刻过同一图案，请先确认已挪动材料或更换木牌。",
    );
  }
  return {
    title: isRepeat ? "相同刀路再次雕刻确认" : "确认开始雕刻",
    message: lines.join("\n"),
    confirmText: isRepeat ? "已挪动材料，确认开刻" : "确认开刻",
    danger: isRepeat,
    requireCheck: isRepeat ? "这份刚刻过。我已经换了料，或挪了位置" : null,
    sha256,
    repeatUnknown,
    origin,
    warnings: riskWarnings,
  };
}

/**
 * 用 ref 标志防重入：标志已置位时直接返回 `undefined`、不执行 `task`；`task` 结束（含抛错）后复位。
 * 开刻流程里等刀路落盘、等确认框都是 await，期间连点按钮不能并发跑出第二条发送流程。
 */
export async function runExclusive(flagRef, task) {
  if (flagRef.current) return undefined;
  flagRef.current = true;
  try {
    return await task();
  } finally {
    flagRef.current = false;
  }
}

/**
 * 开始一次归状态拥有者管理的上传：递增拥有者的序号，返回“结果仍可写回”的判定。
 * 拥有者（HomePage）已卸载，或之后又有新上传 / 移除 / 回填最近任务递增了序号时为 false；
 * 只是切换工具标签卸载了上传组件不影响，结果照样写回拥有者状态，回到标签能看到。
 */
export function beginOwnedUpload(seqRef, ownerMountedRef) {
  const seq = ++seqRef.current;
  return () => Boolean(ownerMountedRef?.current) && seqRef.current === seq;
}

/** 工作台连接参数 → 请求里的连接字段（波特率、Telnet 端口按数字）。握手、开刻、续雕共用。 */
export function workbenchConnectionFields({ connectionMode, serialPort, baudrate, networkHost, telnetPort }) {
  return {
    connection_mode: connectionMode,
    port: serialPort,
    baudrate: Number(baudrate),
    network_host: networkHost,
    network_telnet_port: Number(telnetPort),
  };
}

/** 与后端 `send_result.target` 同格式的规范目标：串口 `端口@波特率`，网口 `主机:端口`。 */
export function workbenchCanonicalTarget({ connectionMode, serialPort, baudrate, networkHost, telnetPort }) {
  return connectionMode === "serial"
    ? `${serialPort}@${Number(baudrate) || 115200}`
    : `${networkHost}:${Number(telnetPort) || 23}`;
}

/**
 * 开刻 / 续雕请求断连、超时或抛错（结果未知）时的发送进度：后端可能已开始加工，已有目标的进度原样保留
 * （急停仍按原通道），否则补上规范目标，保证顶栏急停有处可发。
 */
export function sendProgressForUnknownResult(previous, fallbackTotal, target) {
  if (previous?.target) return previous;
  const warnings = normalizeWarningList(previous?.warnings);
  return {
    sent: previous?.sent ?? 0,
    total: previous?.total ?? fallbackTotal,
    target,
    ...(warnings.length > 0 ? { warnings } : {}),
  };
}

/** 构造点击「断点续雕」时的二次确认弹窗内容，防止误触直接出光或丢步错位。 */
export function workbenchResumeSendPrompt({
  workflow,
  material,
  thickness,
  targetLabel,
  startLine = 1,
  totalLines = 0,
  safetyWarning = "",
  sendWarnings = [],
  controllerOverride = null,
  dryRunStatus = null,
  forceRepeat = false,
} = {}) {
  const safeStart = Math.max(1, Number(startLine) || 1);
  const safeTotal = Number(totalLines) || 0;
  const paramsLine = actualParamsText(workflow);
  const riskWarnings = normalizeWarningList([
    ...workbenchPreviewWarnings(workflow),
    ...(Array.isArray(sendWarnings) ? sendWarnings : workbenchSendWarnings(null, workflow)),
    controllerOverrideWarning(controllerOverride),
    safetyWarning,
  ]);
  const dryRunNotice = formatDryRunConfirmNotice(dryRunStatus);
  const lines = [
    dryRunNotice,
    `目标设备：${targetLabel || "当前连接设备"}`,
    `加工材质：${material || "—"} ${thickness ? `${thickness} mm` : ""}`.trim(),
    `续雕位置：从第 ${safeStart}${safeTotal > 0 ? ` / ${safeTotal}` : ""} 行继续下发（自动先发 $X 解锁）`,
    paramsLine ? `加工参数：${paramsLine}` : "",
    ...riskWarnings.map((w) => `⚠️ 风险提示：${w}`),
    "请现场核实：材料没有挪动、急停或断连没有造成激光头丢步偏移、排风已开启且佩戴护目镜；若坐标系已偏请点取消并重新对刀生成预览。",
  ].filter(Boolean);
  return {
    title: "确认断点续雕",
    message: lines.join("\n"),
    confirmText: `确认从第 ${safeStart} 行续雕`,
    danger: Boolean(forceRepeat),
    ...(forceRepeat ? { requireCheck: "上次可能已刻过。我已经换了料，或挪了位置" } : {}),
    warnings: riskWarnings,
  };
}

// 2026-11-26 工作台矢量文字：多行文本与外框 / 铭牌（复用后端 `/api/text-task/generate` 已有的 `border` 与木牌尺寸）
export const WORKBENCH_TEXT_MAX_LINES = 3;
export const WORKBENCH_TEXT_MAX_CHARS = 72;

/** 规范化工作台文字：统一换行符、最多 3 行、总长不超过 72 个字符（多余的行并到最后一行之后截掉）。 */
export function normalizeWorkbenchText(raw) {
  const lines = String(raw ?? "").replace(/\r\n?/g, "\n").split("\n");
  const kept = lines.slice(0, WORKBENCH_TEXT_MAX_LINES).join("\n");
  return Array.from(kept).slice(0, WORKBENCH_TEXT_MAX_CHARS).join("");
}

/** 文字计数：字符数（按码点，不含换行）与行数。 */
export function workbenchTextStats(text) {
  const value = String(text ?? "");
  return {
    chars: Array.from(value.replace(/\n/g, "")).length,
    lines: value === "" ? 0 : value.split("\n").length,
  };
}

/** 发给后端的文字：去掉每行行尾空白与首尾空行（行内空格保留）。 */
export function workbenchTextPayload(text) {
  return String(text ?? "")
    .split("\n")
    .map((line) => line.replace(/\s+$/u, ""))
    .join("\n")
    .replace(/^\n+|\n+$/g, "");
}

export const TEXT_BORDER_OPTIONS = [
  { value: "none", label: "无外框" },
  { value: "rect", label: "矩形框" },
  { value: "rounded", label: "圆角矩形框" },
  { value: "circle", label: "圆牌" },
  { value: "ellipse", label: "椭圆牌" },
];

/** 工作台“切下外框”勾选框的显示与提交共用条件（N3）：仅在非切割刻法且非表面通用材质时允许提交 `border_cut`。 */
export function textBorderCutAllowed({ textIsCut = false, surfaceOnly = false } = {}) {
  return !textIsCut && !surfaceOnly;
}

/**
 * 外框 / 铭牌请求字段：无外框返回 `{}`；有外框时要木牌尺寸（圆牌只要直径），
 * 返回 `{ border: { shape, style }, width_mm, height_mm }` 或 `{ error }`。
 */
export function textBorderPayload({
  shape,
  double = false,
  cutBorder = false,
  allowCutBorder = true,
  boardWidthMm,
  boardHeightMm,
  maxWidthMm = 2000,
  maxHeightMm = 2000,
}) {
  if (!shape || shape === "none") return {};
  if (!TEXT_BORDER_OPTIONS.some((opt) => opt.value === shape)) return { error: `不认识的外框样式：${shape}` };
  const num = (value) => {
    const text = String(value ?? "").trim();
    if (text === "") return null;
    const n = Number(text);
    return Number.isFinite(n) && n > 0 ? n : NaN;
  };
  const w = num(boardWidthMm);
  const h = shape === "circle" ? w : num(boardHeightMm);
  if (w === null || h === null) {
    return { error: shape === "circle" ? "加圆牌要填木牌直径" : "加外框要填木牌宽和高" };
  }
  if (Number.isNaN(w) || Number.isNaN(h)) return { error: "木牌尺寸要填大于 0 的数字（mm）" };
  if (w > maxWidthMm || h > maxHeightMm) {
    return { error: `木牌 ${w} × ${h} mm 超出机器行程 ${maxWidthMm} × ${maxHeightMm} mm` };
  }
  return {
    border: { shape, style: double ? "double" : "single" },
    ...(cutBorder && allowCutBorder ? { border_cut: true } : {}),
    width_mm: w,
    height_mm: h,
  };
}

// 2026-11-26 工作台「最近任务」：把历史任务的参数回填到左侧表单（不重发旧刀路，回填后要重新计算轨迹，开刻门禁照常）
const RECENT_SOURCE_LABEL = { text: "文字", image: "图片", draw: "画板", gcode: "G-code" };

/** 历史任务的文字刻法（与 `resolveTextStyle` 的取值对应）。 */
export function recentTextStyle(input = {}) {
  const laserMode = String(input.laser_mode || "").toLowerCase();
  const engraving = String(input.engraving_mode || "").toLowerCase();
  if (laserMode === "cut" || engraving === "cut") return "cut";
  const fill = String(input.text_fill || "").toLowerCase();
  if (fill === "fill" || fill === "hatch") return fill;
  return "outline";
}

/** 下拉里一行的说明：时间 · 来源 · 内容 · 材料。 */
export function recentTaskLabel(workflow, now = Date.now()) {
  const input = workflow?.input || {};
  const source = RECENT_SOURCE_LABEL[workflow?.source_type] || "任务";
  const seconds = Number(workflow?.updated_at ?? workflow?.created_at);
  let when = "";
  if (Number.isFinite(seconds) && seconds > 0) {
    const date = new Date(seconds * 1000);
    const pad = (n) => String(n).padStart(2, "0");
    const sameDay = new Date(now).toDateString() === date.toDateString();
    when = sameDay
      ? `${pad(date.getHours())}:${pad(date.getMinutes())}`
      : `${date.getMonth() + 1}/${date.getDate()} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
  }
  const text = typeof input.text === "string" ? input.text.replace(/\s*\n\s*/g, " / ").trim() : "";
  const rawFile = typeof input.image_file === "string" && input.image_file.trim()
    ? input.image_file.trim()
    : typeof input.image_path === "string" && input.image_path.trim()
      ? input.image_path.trim()
      : typeof input.gcode_file === "string" && input.gcode_file.trim()
        ? input.gcode_file.trim()
        : typeof input.gcode_path === "string" && input.gcode_path.trim()
          ? input.gcode_path.trim()
          : "";
  const fileName = rawFile ? rawFile.split(/[\\/]/).pop() || rawFile : "";
  const snippet = text || fileName;
  const content = snippet ? `“${Array.from(snippet).slice(0, 16).join("")}${Array.from(snippet).length > 16 ? "…" : ""}”` : "";
  const material = input.material || workflow?.material || workflow?.confirmation_snapshot?.material || "";
  const thickness = Number(input.thickness_mm ?? workflow?.thickness_mm);
  const materialText = material ? `${material}${Number.isFinite(thickness) && thickness > 0 ? ` ${thickness}mm` : ""}` : "";
  return [when, source, content, materialText].filter(Boolean).join(" · ");
}

function extractRecallCustomParams(workflow) {
  if (!workflow || workflow.source_type === "gcode") return null;
  const input = workflow.input || {};
  const manual =
    input.manual_params && typeof input.manual_params === "object" && !Array.isArray(input.manual_params)
      ? input.manual_params
      : null;
  const isBorderCutFeedback = workflow.feedback_origin?.target_stage === "border_cut";
  const isRegenerated =
    !isBorderCutFeedback
    && typeof workflow.regenerated_from === "string"
    && workflow.regenerated_from.trim() !== "";
  if (!manual && !isRegenerated) return null;

  const actual = workflow.artifacts?.actual_params;
  const scale = Number(actual?.power_scale) > 0 ? Number(actual.power_scale) : 1000;
  const power = (Number(actual?.laser_max_power) * 100) / scale;
  const feed = Number(actual?.feed_rate);
  const passes = Number(actual?.passes ?? 1);
  if ([power, feed, passes].every(Number.isFinite) && power > 0 && feed > 0 && passes > 0) {
    return {
      power: String(Math.round(power * 10) / 10),
      feed: String(Math.round(feed)),
      passes: String(Math.round(passes)),
    };
  }
  if (manual) {
    const mPower = Number(manual.power_percent);
    const mFeed = Number(manual.feed_rate);
    const mPasses = Number(manual.passes ?? 1);
    if ([mPower, mFeed, mPasses].every(Number.isFinite) && mPower > 0 && mFeed > 0 && mPasses > 0) {
      return {
        power: String(Math.round(mPower * 10) / 10),
        feed: String(Math.round(mFeed)),
        passes: String(Math.round(mPasses)),
      };
    }
  }
  return null;
}

/**
 * 历史任务可回填的字段；拿不出任何可用参数时返回 null。
 * 文字任务回填文字、字高、刻法、雕刻路线、对刀起点与外框；图片任务回填原图路径、尺寸、转换模式与高级项；
 * G-code 任务回填刀路文件路径；所有任务回填材料、厚度与填充/切割/走刀设置，
 * 仅原任务含 `input.manual_params` 或 `regenerated_from` 时才回填自定义功率 / 速度 / 遍数（C1-6）。
 */
export function recentTaskRecall(workflow) {
  if (!workflow || typeof workflow !== "object") return null;
  const input = workflow.input || {};
  const out = {};
  const material = input.material || workflow.material || workflow.confirmation_snapshot?.material;
  if (material) out.material = String(material);
  const thickness = Number(input.thickness_mm ?? workflow.thickness_mm ?? workflow.confirmation_snapshot?.thickness_mm);
  if (Number.isFinite(thickness) && thickness > 0) out.thickness = String(thickness);
  if (workflow.source_type === "text" && typeof input.text === "string" && input.text.trim()) {
    out.tool = "text";
    out.text = normalizeWorkbenchText(input.text);
    const size = Number(input.font_size_mm);
    if (Number.isFinite(size) && size > 0) out.fontSizeMm = size;
    out.textStyle = recentTextStyle(input);
    out.textOrigin = input.origin === "lower_left" ? "lower_left" : "center";
    const rawRoute = input.engrave_route ?? workflow.artifacts?.engrave_route;
    if (rawRoute === "vector" || rawRoute === "image") {
      out.engraveRoute = rawRoute;
    }
    const shape = input.border && typeof input.border === "object" ? String(input.border.shape || "rect") : "none";
    out.textBorder = TEXT_BORDER_OPTIONS.some((opt) => opt.value === shape)
      ? {
          shape,
          double: input.border?.style === "double",
          ...(input.border_cut || input.border?.cut ? { cutBorder: true } : {}),
          boardWidthMm: input.border && Number(input.width_mm) > 0 ? String(input.width_mm) : "",
          boardHeightMm: input.border && Number(input.height_mm) > 0 ? String(input.height_mm) : "",
        }
      : { shape: "none", double: false, boardWidthMm: "", boardHeightMm: "" };
  } else if (workflow.source_type === "image") {
    const imageFile = typeof input.image_file === "string" && input.image_file.trim()
      ? input.image_file.trim()
      : typeof input.image_path === "string" && input.image_path.trim()
        ? input.image_path.trim()
        : "";
    if (imageFile) {
      out.tool = "image";
      out.imagePath = imageFile;
      out.imageName = imageFile.split(/[\\/]/).pop() || imageFile;
      out.imageWidthMm = Number(input.width_mm) > 0 ? String(input.width_mm) : "";
      out.imageHeightMm = Number(input.height_mm) > 0 ? String(input.height_mm) : "";
      out.imageMode = normalizeImageMode(input.image_mode);
      out.imageEngravingMode = input.engraving_mode === "outline" ? "outline" : "raster";
      const optNumText = (val) => (val != null && val !== "" && Number.isFinite(Number(val)) ? String(Number(val)) : "");
      out.imageExtras = {
        ...DEFAULT_IMAGE_EXTRAS,
        negative: Boolean(input.negative),
        passThrough: Boolean(input.pass_through),
        dotWidthMm: Number(input.dot_width_mm) > 0 ? String(input.dot_width_mm) : "",
        halftoneCellMm: Number(input.halftone_cell_mm) > 0 ? String(input.halftone_cell_mm) : "",
        halftoneAngleDeg: optNumText(input.halftone_angle_deg),
        grayMinPowerPercent: optNumText(input.gray_min_power_percent),
        intervalScale: Number(input.line_interval_scale) > 0 ? String(input.line_interval_scale) : "",
        midtoneGamma: Number(input.midtone_gamma) > 0 && Number(input.midtone_gamma) !== 1 ? String(input.midtone_gamma) : "",
      };
    }
  } else if (workflow.source_type === "gcode") {
    const gcodeFile = typeof input.gcode_file === "string" && input.gcode_file.trim()
      ? input.gcode_file.trim()
      : typeof input.gcode_path === "string" && input.gcode_path.trim()
        ? input.gcode_path.trim()
        : "";
    if (gcodeFile) {
      out.tool = "gcode";
      out.gcodePath = gcodeFile;
      out.gcodeName = gcodeFile.split(/[\\/]/).pop() || gcodeFile;
    }
  }
  const fillPatch = settingsFromWorkflowInput(input);
  if (Object.keys(fillPatch).length > 0) {
    out.fillSettingsPatch = fillPatch;
  }
  const custom = extractRecallCustomParams(workflow);
  if (custom) {
    out.custom = custom;
  }
  return Object.keys(out).length > 0 ? out : null;
}
