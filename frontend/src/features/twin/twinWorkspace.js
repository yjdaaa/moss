// 数字孪生机台物理空间包络、工作区行程、板材摆位配置与手填行程校验。
import { connectionTargetKey } from "../../shared/device/deviceConnection.js";

function clamp(val, min, max) {
  return Math.min(max, Math.max(min, val));
}

/**
 * 大鱼 DIY 翼宿 V1.0 (Yisu V1.0) 真实硬件与图纸包物理参数基线：
 * - 标称有效雕刻行程：100 × 100 mm（安全边距 5mm 时为 90 × 90 mm）
 * - 切割垫板：121.9 × 121.9 × 4.5 mm（底板外框 193 × 222 × 6 mm）
 * - 运动机构：3 根 140mm MGN9H 线性导轨 + 2 台 42 步进电机 (高 40mm) + Ø8×186mm 联动光轴 + GT2 同步带
 * - 激光总成：PETG 打印《激光头转接板_5W》+《X轴连接件》+《线束固定器》+ 24V 5W 半导体激光头
 * - 排烟与外罩：后置 4028 风扇 (24V 10000RPM) + G3 主板盖 + 3mm 半透亚克力顶部观察板 (186.8×213mm) 与前遮光板 (158×107mm)
 */
export const YISU_V1_PROFILE = {
  modelName: "大鱼 DIY 翼宿 V1.0",
  xTravelMm: 100,
  yTravelMm: 100,
  zTravelMm: 20,
  safeMarginMm: 5,
  cuttingMatSizeMm: 121.9,
  chassisWidthMm: 193,
  chassisDepthMm: 222,
  chassisHeightMm: 107,
  railSpec: "3 × 140mm MGN9H 线性滑轨",
  motorSpec: "2 × 42 步进电机 (40mm) + Ø8×186mm 联动轴",
  laserSpec: "24V 5W 激光头 + PETG 5W转接板总成",
  fanSpec: "4028 排烟风扇 (24V 10000RPM)",
};

/**
 * 计算三维机台工作区尺寸、板材外框尺寸、板材台面起点坐标 (`offsetX`, `offsetY`) 与雕刻内容在材料内的相对位置 (`textOffsetX`, `textOffsetY`)。
 * - 默认情况（`materialConfig.autoSize !== false`）下，板材宽高与 G-code 刀路包络严格 1:1 同步；
 * - 支持用户手动调整材料外框尺寸（`widthMm`、`heightMm`、`thicknessMm`，自动限制不小于雕刻刀路尺寸且不超出机台行程）；
 * - 支持调整激光雕刻文字/刀路在材料内的位置（`textOffsetX`、`textOffsetY`），严格钳制在材料四周边距内（`0 <= minX + textOffsetX` 且 `maxX + textOffsetX <= materialWidthMm`），确保怎么调整都在材料内部、绝不超出材料外框。
 */
export function resolveMachineWorkspace(
  machineLimits,
  toolpathBounds,
  workflowArtifacts,
  materialConfig = null,
) {
  const xTravelMm = Number(machineLimits?.x_travel_mm) > 0
    ? Number(machineLimits.x_travel_mm)
    : YISU_V1_PROFILE.xTravelMm;
  const yTravelMm = Number(machineLimits?.y_travel_mm) > 0
    ? Number(machineLimits.y_travel_mm)
    : YISU_V1_PROFILE.yTravelMm;
  const zTravelMm = Number(machineLimits?.z_travel_mm) > 0
    ? Number(machineLimits.z_travel_mm)
    : YISU_V1_PROFILE.zTravelMm;

  // G-code 刀路包络真实尺寸
  const minBoundX = Number.isFinite(Number(toolpathBounds?.minX)) ? Number(toolpathBounds.minX) : 0;
  const minBoundY = Number.isFinite(Number(toolpathBounds?.minY)) ? Number(toolpathBounds.minY) : 0;
  const maxBoundX = Number.isFinite(Number(toolpathBounds?.maxX)) ? Number(toolpathBounds.maxX) : 0;
  const maxBoundY = Number.isFinite(Number(toolpathBounds?.maxY)) ? Number(toolpathBounds.maxY) : 0;

  const gcodeWidth = Number(toolpathBounds?.widthMm) > 0
    ? Number(toolpathBounds.widthMm)
    : Math.max(0, maxBoundX - Math.min(0, minBoundX));
  const gcodeHeight = Number(toolpathBounds?.heightMm) > 0
    ? Number(toolpathBounds.heightMm)
    : Math.max(0, maxBoundY - Math.min(0, minBoundY));

  const rawAutoW = gcodeWidth > 0
    ? gcodeWidth
    : Number(workflowArtifacts?.width_mm) > 0
    ? Number(workflowArtifacts.width_mm)
    : Math.min(60, xTravelMm);
  const rawAutoH = gcodeHeight > 0
    ? gcodeHeight
    : Number(workflowArtifacts?.height_mm) > 0
    ? Number(workflowArtifacts.height_mm)
    : Math.min(60, yTravelMm);

  const autoWidthMm = clamp(Number(rawAutoW.toFixed(1)), 1, xTravelMm);
  const autoHeightMm = clamp(Number(rawAutoH.toFixed(1)), 1, yTravelMm);

  // 允许用户在 [1, xTravelMm] / [1, yTravelMm] 范围内自由调节 3D 材料外框宽高 W/H；
  // 当材料宽高小于原始刀路包络时自动计算缩放比 toolpathScaleX/Y，确保刀路与激光头始终跟随材料且不越界
  const minMatWidthMm = 1;
  const minMatHeightMm = 1;

  const isCustomSize = materialConfig?.autoSize === false;
  const parsedCustomW = Number(materialConfig?.widthMm);
  const parsedCustomH = Number(materialConfig?.heightMm);
  const materialWidthMm = isCustomSize && Number.isFinite(parsedCustomW) && parsedCustomW > 0
    ? clamp(Number(parsedCustomW.toFixed(1)), minMatWidthMm, xTravelMm)
    : autoWidthMm;
  const materialHeightMm = isCustomSize && Number.isFinite(parsedCustomH) && parsedCustomH > 0
    ? clamp(Number(parsedCustomH.toFixed(1)), minMatHeightMm, yTravelMm)
    : autoHeightMm;
  const thicknessMm = clamp(
    Number(materialConfig?.thicknessMm ?? workflowArtifacts?.thickness_mm) || 3,
    0.5,
    20,
  );

  // 材料在机台台面上的起点坐标 (X0, Y0)，钳制在机台有效行程内
  const maxMaterialOffsetX = Math.max(0, Number((xTravelMm - materialWidthMm).toFixed(1)));
  const maxMaterialOffsetY = Math.max(0, Number((yTravelMm - materialHeightMm).toFixed(1)));
  const offsetX = clamp(
    Number(Number(materialConfig?.offsetX || 0).toFixed(1)),
    0,
    maxMaterialOffsetX,
  );
  const offsetY = clamp(
    Number(Number(materialConfig?.offsetY || 0).toFixed(1)),
    0,
    maxMaterialOffsetY,
  );

  // 激光雕刻文字/刀路在材料内部的相对位置 (textOffsetX, textOffsetY)
  // 严格限制在 [minTextOffset, maxTextOffset] 闭区间内，保证雕刻轨迹任何一点都不超出材料四边
  const contentMaxX = Math.max(gcodeWidth, maxBoundX);
  const contentMaxY = Math.max(gcodeHeight, maxBoundY);
  const toolpathScaleX = contentMaxX > 0 && materialWidthMm < contentMaxX
    ? Number((materialWidthMm / contentMaxX).toFixed(4))
    : 1;
  const toolpathScaleY = contentMaxY > 0 && materialHeightMm < contentMaxY
    ? Number((materialHeightMm / contentMaxY).toFixed(4))
    : 1;
  const effectiveContentMaxX = Number((contentMaxX * toolpathScaleX).toFixed(2));
  const effectiveContentMaxY = Number((contentMaxY * toolpathScaleY).toFixed(2));

  const minTextOffsetX = minBoundX < 0
    ? clamp(Number((-minBoundX * toolpathScaleX).toFixed(1)), 0, materialWidthMm)
    : 0;
  const minTextOffsetY = minBoundY < 0
    ? clamp(Number((-minBoundY * toolpathScaleY).toFixed(1)), 0, materialHeightMm)
    : 0;
  const maxTextOffsetX = Math.max(
    minTextOffsetX,
    Number(Math.max(0, materialWidthMm - effectiveContentMaxX).toFixed(1)),
  );
  const maxTextOffsetY = Math.max(
    minTextOffsetY,
    Number(Math.max(0, materialHeightMm - effectiveContentMaxY).toFixed(1)),
  );

  const rawTextOffsetX = Number(
    materialConfig?.textOffsetX ?? materialConfig?.contentOffsetX ?? 0,
  );
  const rawTextOffsetY = Number(
    materialConfig?.textOffsetY ?? materialConfig?.contentOffsetY ?? 0,
  );
  const textOffsetX = clamp(
    Number((Number.isFinite(rawTextOffsetX) ? rawTextOffsetX : 0).toFixed(1)),
    minTextOffsetX,
    maxTextOffsetX,
  );
  const textOffsetY = clamp(
    Number((Number.isFinite(rawTextOffsetY) ? rawTextOffsetY : 0).toFixed(1)),
    minTextOffsetY,
    maxTextOffsetY,
  );

  // 雕刻刀路与激光头在机台世界坐标系下的合成起点 (材料起点 + 材料内偏移)
  const toolpathOffsetX = Number((offsetX + textOffsetX).toFixed(1));
  const toolpathOffsetY = Number((offsetY + textOffsetY).toFixed(1));

  return {
    modelName: YISU_V1_PROFILE.modelName,
    xTravelMm,
    yTravelMm,
    zTravelMm,
    offsetX,
    offsetY,
    textOffsetX,
    textOffsetY,
    toolpathOffsetX,
    toolpathOffsetY,
    toolpathScaleX,
    toolpathScaleY,
    hasHardwareLimits: Boolean(
      machineLimits?.from_hardware ||
      (Number(machineLimits?.x_travel_mm) > 0 && Number(machineLimits?.y_travel_mm) > 0 && machineLimits?.from_hardware !== false)
    ),
    material: {
      name: materialConfig?.name || workflowArtifacts?.material || "椴木板",
      widthMm: materialWidthMm,
      heightMm: materialHeightMm,
      thicknessMm,
      minWidthMm: minMatWidthMm,
      minHeightMm: minMatHeightMm,
      autoWidthMm,
      autoHeightMm,
      autoSize: !isCustomSize,
      offsetX,
      offsetY,
      maxOffsetX: maxMaterialOffsetX,
      maxOffsetY: maxMaterialOffsetY,
      textOffsetX,
      textOffsetY,
      minTextOffsetX,
      maxTextOffsetX,
      minTextOffsetY,
      maxTextOffsetY,
      toolpathOffsetX,
      toolpathOffsetY,
      toolpathScaleX,
      toolpathScaleY,
    },
  };
}

export const MAX_XY_TRAVEL_MM = 2000;
export const MAX_Z_TRAVEL_MM = 500;

export function normalizeWorkspaceLimits(patch = {}, base = null) {
  const fallback = base || {
    x_travel_mm: YISU_V1_PROFILE.xTravelMm,
    y_travel_mm: YISU_V1_PROFILE.yTravelMm,
    z_travel_mm: YISU_V1_PROFILE.zTravelMm,
    from_hardware: false,
  };
  return {
    ...fallback,
    ...patch,
    x_travel_mm: clamp(
      Number(patch?.x_travel_mm ?? fallback.x_travel_mm) || YISU_V1_PROFILE.xTravelMm,
      20,
      MAX_XY_TRAVEL_MM,
    ),
    y_travel_mm: clamp(
      Number(patch?.y_travel_mm ?? fallback.y_travel_mm) || YISU_V1_PROFILE.yTravelMm,
      20,
      MAX_XY_TRAVEL_MM,
    ),
    z_travel_mm: clamp(
      Number(patch?.z_travel_mm ?? fallback.z_travel_mm) || YISU_V1_PROFILE.zTravelMm,
      5,
      MAX_Z_TRAVEL_MM,
    ),
  };
}

/** 数字孪生材料配置本地存储键（N6：材料内偏移控件已删除，读写时恒置 0 并清除遗留偏移键）。 */
export const TWIN_MATERIAL_STORAGE_KEY = "moss_yisu_material_config_v1";
const LEGACY_TWIN_OFFSET_KEYS = ["textOffsetX", "textOffsetY", "contentOffsetX", "contentOffsetY"];

function sanitizeTwinMaterialBase(raw) {
  const src = raw && typeof raw === "object" ? raw : {};
  return {
    autoSize: Boolean(src.autoSize),
    widthMm: Number(src.widthMm) > 0 ? Number(src.widthMm) : 80,
    heightMm: Number(src.heightMm) > 0 ? Number(src.heightMm) : 80,
    thicknessMm: Number(src.thicknessMm) > 0 ? Number(src.thicknessMm) : 3,
    offsetX: Number.isFinite(Number(src.offsetX)) ? Number(src.offsetX) : 0,
    offsetY: Number.isFinite(Number(src.offsetY)) ? Number(src.offsetY) : 0,
  };
}

/**
 * 读取数字孪生材料配置：恒令 `textOffsetX = 0`、`textOffsetY = 0`，
 * 若本地存储中残留旧偏移字段则当场清理写回，确保 3D 预览与真实刀路一致。
 */
export function loadTwinMaterialConfig(storage = globalThis.localStorage) {
  try {
    const raw = storage?.getItem?.(TWIN_MATERIAL_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === "object") {
        const cleaned = sanitizeTwinMaterialBase(parsed);
        const hadLegacyOffset = LEGACY_TWIN_OFFSET_KEYS.some((key) => key in parsed);
        if (hadLegacyOffset) {
          try {
            storage?.setItem?.(TWIN_MATERIAL_STORAGE_KEY, JSON.stringify(cleaned));
          } catch (_writeErr) {
            // 存储不可写时仍保证内存态偏移归零
          }
        }
        return { ...cleaned, textOffsetX: 0, textOffsetY: 0 };
      }
    }
  } catch (_e) {
    // ignore
  }
  return {
    autoSize: false,
    widthMm: 80,
    heightMm: 80,
    thicknessMm: 3,
    offsetX: 0,
    offsetY: 0,
    textOffsetX: 0,
    textOffsetY: 0,
  };
}

/** 合并并持久化数字孪生材料配置：丢弃任何材料内偏移字段，内存态恒保持 `textOffsetX = 0, textOffsetY = 0`。 */
export function saveTwinMaterialConfig(prev, patch, storage = globalThis.localStorage) {
  const merged = { ...(prev && typeof prev === "object" ? prev : {}), ...(patch && typeof patch === "object" ? patch : {}) };
  const cleaned = sanitizeTwinMaterialBase(merged);
  try {
    storage?.setItem?.(TWIN_MATERIAL_STORAGE_KEY, JSON.stringify(cleaned));
  } catch (_e) {
    // ignore
  }
  return { ...cleaned, textOffsetX: 0, textOffsetY: 0 };
}

/** 校验数字孪生手填 X/Y 行程输入（空串表示清除手填恢复固件/默认，否则须在 minMm～maxMm 范围内）。 */
export function validateManualTravelInput(raw, { minMm = 20, maxMm = 2000 } = {}) {
  const trimmed = String(raw ?? "").trim();
  if (trimmed === "") {
    return { ok: true, value: null, error: "" };
  }
  const num = Number(trimmed);
  if (!Number.isFinite(num)) {
    return { ok: false, value: null, error: `请输入有效数字（${minMm}～${maxMm} mm）` };
  }
  if (num < minMm) {
    return { ok: false, value: null, error: `行程不能小于 ${minMm} mm（留空可恢复默认或固件行程）` };
  }
  if (num > maxMm) {
    return { ok: false, value: null, error: `行程不能超过 ${maxMm} mm` };
  }
  return { ok: true, value: num, error: "" };
}

/** 合并同设备目标的 X/Y 手填行程防抖补丁，防止快速连续输入 X 与 Y 时后者覆盖前者。 */
export function mergePendingTravelPatch(pending, target, field, value) {
  if (pending && connectionTargetKey(pending.target) === connectionTargetKey(target)) {
    return {
      patch: { ...pending.patch, [field]: value },
      target,
    };
  }
  return {
    patch: { [field]: value },
    target,
  };
}

/** 从待提交防抖补丁中移除单轴字段（单轴输入非法时只取消该轴，保留另一轴已合并的有效改动）。 */
export function removePendingTravelField(pending, field) {
  if (!pending?.patch || !(field in pending.patch)) return pending;
  const nextPatch = { ...pending.patch };
  delete nextPatch[field];
  if (Object.keys(nextPatch).length === 0) return null;
  return { ...pending, patch: nextPatch };
}
