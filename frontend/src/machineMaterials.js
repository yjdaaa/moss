/**
 * 每台机器材料参数表（融合技术书 r111）的前端纯逻辑：
 * 来源标签文字、两份参数（这台机器实测 / 通用推荐）展示数据、
 * 手动修改与标定选格的保存位置决策、以及 `POST /api/machines` 载荷构造。
 * 保持零 React 依赖，供材料实验室、工作台、弹窗与单元测试共用。
 */

import { isSurfaceKey, powerScaleToPercent } from "./features/materials/materialLabState.js";
import { thicknessesEqual } from "./materialSelectState.js";

export const MACHINE_MATERIAL_MODES = [
  { id: "raster", label: "光栅雕刻" },
  { id: "outline", label: "轮廓扫描" },
  { id: "cut", label: "边缘切割" },
  { id: "photo", label: "照片" },
];

const VALID_MACHINE_MODES = new Set(MACHINE_MATERIAL_MODES.map((m) => m.id));

/** 返回用途中文名。 */
export function machineMaterialModeLabel(mode) {
  const hit = MACHINE_MATERIAL_MODES.find((m) => m.id === mode);
  return hit ? hit.label : String(mode || "");
}

/** 把秒级时间戳格式化为本地 `月/日`；无效或 <= 0 返回空串。 */
export function formatShortMonthDay(unixSec) {
  const sec = Number(unixSec);
  if (!Number.isFinite(sec) || sec <= 0) return "";
  const date = new Date(sec * 1000);
  if (Number.isNaN(date.getTime())) return "";
  return `${date.getMonth() + 1}/${date.getDate()}`;
}

/**
 * 格式化 `param_source`（来自推荐接口、预览 `artifacts` 或机器名册条目）为界面来源标签：
 * - 命中机器实测：`这台机器实测 · <机器名> · 月/日`（工作台等紧凑处 `includeMachineName=false` 省去机器名）
 * - 通用库或未命中：`通用推荐`
 */
export function formatParamSourceLabel(paramSource, { includeMachineName = false } = {}) {
  if (paramSource && typeof paramSource === "object" && paramSource.kind === "machine") {
    const parts = ["这台机器实测"];
    if (includeMachineName) {
      const name = String(paramSource.machine_name ?? paramSource.display_name ?? "").trim();
      if (name) parts.push(name);
    }
    const dateStr = formatShortMonthDay(paramSource.updated_at);
    if (dateStr) parts.push(dateStr);
    return parts.join(" · ");
  }
  return "通用推荐";
}

/**
 * 解析机器名册 `materials` 的键 `<材料>|<厚度>|<用途>`。
 * 无效键返回 null。
 */
export function parseMachineMaterialKey(key) {
  const raw = String(key ?? "");
  const lastBar = raw.lastIndexOf("|");
  if (lastBar <= 0) return null;
  const mode = raw.slice(lastBar + 1).trim().toLowerCase();
  if (!VALID_MACHINE_MODES.has(mode)) return null;
  const head = raw.slice(0, lastBar);
  const prevBar = head.lastIndexOf("|");
  if (prevBar <= 0) return null;
  const material = head.slice(0, prevBar).trim();
  const thickness = head.slice(prevBar + 1).trim();
  if (!material || !thickness || material.includes("|")) return null;
  if (isSurfaceKey(thickness) && mode === "cut") return null;
  return { material, thickness, mode };
}

function thicknessMatches(stored, target) {
  const a = String(stored ?? "").trim();
  const b = String(target ?? "").trim();
  if (!a || !b) return false;
  if (a === b) return true;
  if (isSurfaceKey(a) || isSurfaceKey(b)) return false;
  return thicknessesEqual(a, b);
}

/**
 * 在已登记机器的 `materials` 表里按材料名（含别名，不区分大小写）、厚度（数值等价或 surface）与用途查找实测条目。
 */
export function findMachineMaterialEntry(machine, materialName, aliases, thicknessKey, mode) {
  const matMap = machine?.materials;
  if (!matMap || typeof matMap !== "object" || Array.isArray(matMap)) return null;
  const normMode = String(mode ?? "").trim().toLowerCase();
  if (!VALID_MACHINE_MODES.has(normMode)) return null;
  const candidates = [
    String(materialName ?? "").trim(),
    ...(Array.isArray(aliases) ? aliases.map((a) => String(a ?? "").trim()) : []),
  ]
    .filter(Boolean)
    .map((s) => s.toLowerCase());
  if (candidates.length === 0) return null;

  for (const [key, entry] of Object.entries(matMap)) {
    if (!entry || typeof entry !== "object") continue;
    const parsed = parseMachineMaterialKey(key);
    if (!parsed || parsed.mode !== normMode) continue;
    if (!thicknessMatches(parsed.thickness, thicknessKey)) continue;
    if (candidates.includes(parsed.material.toLowerCase())) {
      return { key, entry };
    }
  }
  return null;
}

/**
 * 把一条参数（机器实测或通用库单元）格式化为 `功率 X% · 速度 Y mm/min · N 遍`（照片用途另附中间调）。
 * 缺少有效功率或速度时返回空串。
 */
export function formatMaterialParamsLine(entry, { includeMidtone = false } = {}) {
  if (!entry || typeof entry !== "object") return "";
  const power = Number(entry.laser_max_power);
  const feed = Number(entry.feed_rate);
  if (!Number.isFinite(power) || !Number.isFinite(feed) || feed <= 0) return "";
  const pct = powerScaleToPercent(power);
  const passes = Math.max(1, Math.round(Number(entry.passes) || 1));
  const parts = [`功率 ${pct}%`, `速度 ${Math.round(feed)} mm/min`, `${passes} 遍`];
  if (includeMidtone) {
    const gamma = Number(entry.midtone_gamma);
    const displayGamma = Number.isFinite(gamma) && gamma >= 0.4 && gamma <= 2.5 ? gamma : 1;
    parts.push(`中间调 ${displayGamma.toFixed(2)}`);
  }
  return parts.join(" · ");
}

function findLibraryThicknessEntry(materialsMap, materialName, thicknessKey) {
  const map = materialsMap && typeof materialsMap === "object" ? materialsMap : {};
  const mat = materialName ? map[materialName] : null;
  if (!mat || typeof mat !== "object") return { aliases: [], thickObj: null };
  const aliases = Array.isArray(mat.aliases) ? mat.aliases : [];
  const thicknesses = mat.thicknesses && typeof mat.thicknesses === "object" ? mat.thicknesses : {};
  const keyStr = String(thicknessKey ?? "");
  const matchedKey = Object.prototype.hasOwnProperty.call(thicknesses, keyStr)
    ? keyStr
    : Object.keys(thicknesses).find((k) => thicknessMatches(k, keyStr));
  return { aliases, thickObj: matchedKey ? thicknesses[matchedKey] : null };
}

/**
 * 构造材料实验室某材料·厚度下各用途（光栅 / 轮廓 / 切割 / 照片）的两份参数展示数据。
 * - `registeredMachine` 非空表示当前连着且这台机器已在名册里；
 * - 为空时只展示通用推荐，并附上方提示“连上机器后显示这台机器的实测参数”。
 */
export function buildMaterialDualRows({
  materialsMap = {},
  materialName = "",
  thicknessKey = "",
  registeredMachine = null,
} = {}) {
  const surface = isSurfaceKey(thicknessKey);
  const connectedRegistered = Boolean(registeredMachine && (registeredMachine.id || registeredMachine.display_name));
  const machineName = String(registeredMachine?.display_name ?? "").trim();
  const { aliases, thickObj } = findLibraryThicknessEntry(materialsMap, materialName, thicknessKey);
  const modes = surface
    ? MACHINE_MATERIAL_MODES.filter((m) => m.id !== "cut")
    : MACHINE_MATERIAL_MODES;

  const machineRasterHit = connectedRegistered
    ? findMachineMaterialEntry(registeredMachine, materialName, aliases, thicknessKey, "raster")
    : null;

  const rows = modes.map(({ id: mode, label }) => {
    const includeMidtone = mode === "photo";
    const libraryCell = !thickObj
      ? null
      : mode === "cut"
        ? thickObj.cut || null
        : mode === "outline"
          ? thickObj.engrave?.outline || null
          : thickObj.engrave?.raster || null;
    const libraryLine = formatMaterialParamsLine(libraryCell, { includeMidtone });

    if (!connectedRegistered) {
      return {
        mode,
        label,
        includeMidtone,
        hasEffective: Boolean(libraryLine),
        effectiveText: libraryLine || "暂无参数",
        sourceKind: "library",
        sourceLabel: "通用推荐",
        hasMachineValue: false,
        canClear: false,
        libraryFallbackText: "",
        uncalibratedHint: "",
      };
    }

    const machineHit = findMachineMaterialEntry(registeredMachine, materialName, aliases, thicknessKey, mode);
    if (machineHit) {
      const entry = machineHit.entry;
      const effectiveText = formatMaterialParamsLine(entry, { includeMidtone }) || "暂无参数";
      const sourceLabel = formatParamSourceLabel(
        {
          kind: "machine",
          machine_name: machineName,
          source: entry.source,
          updated_at: entry.updated_at,
        },
        { includeMachineName: true },
      );
      return {
        mode,
        label,
        includeMidtone,
        hasEffective: effectiveText !== "暂无参数",
        effectiveText,
        sourceKind: "machine",
        sourceLabel,
        hasMachineValue: true,
        canClear: true,
        libraryFallbackText: libraryLine
          ? `通用推荐：${libraryLine}（没有实测值时才用）`
          : "通用推荐：暂无（没有实测值时才用）",
        uncalibratedHint: "",
      };
    }

    // 照片用途未单独实测但同材料厚度有光栅实测时，后端照片预览会沿用光栅功率/速度 + 中间调 1.00；
    // 如实展示当前实际生效值，同时明确提示照片本身尚未单独实测、且不提供错误的清除按钮。
    if (mode === "photo" && machineRasterHit) {
      const fallbackLine = formatMaterialParamsLine(
        { ...machineRasterHit.entry, midtone_gamma: 1 },
        { includeMidtone: true },
      );
      return {
        mode,
        label,
        includeMidtone,
        hasEffective: Boolean(fallbackLine),
        effectiveText: fallbackLine || libraryLine || "暂无参数",
        sourceKind: "machine_fallback",
        sourceLabel: "沿用光栅实测",
        hasMachineValue: false,
        canClear: false,
        libraryFallbackText: libraryLine
          ? `通用推荐：${libraryLine}（没有实测值时才用）`
          : "",
        uncalibratedHint: "还没在这台机器上实测（当前沿用光栅实测，中间调默认 1.00）",
      };
    }

    return {
      mode,
      label,
      includeMidtone,
      hasEffective: Boolean(libraryLine),
      effectiveText: libraryLine || "暂无参数",
      sourceKind: "library",
      sourceLabel: "通用推荐",
      hasMachineValue: false,
      canClear: false,
      libraryFallbackText: "",
      uncalibratedHint: "还没在这台机器上实测",
    };
  });

  return {
    connectedRegistered,
    machineName,
    headerNotice: connectedRegistered ? "" : "连上机器后显示这台机器的实测参数",
    rows,
  };
}

/**
 * 材料实验室「选这一格存为推荐」在连着已登记机器时的默认保存位置：
 * 综合测试卡默认选“这台机器”（`"machine"`），普通矩阵与线距测试默认选“通用推荐”（`"library"`）。
 */
export function defaultSelectCellSaveTarget(matrixPreview) {
  return matrixPreview?.test_type === "card" ? "machine" : "library";
}

/**
 * 手动修改材料参数弹窗在连着已登记机器时是否允许保存：
 * 必须明确选“只改这台机器”（`"machine"`）或“改通用推荐”（`"library"`），默认不预选、未选不能保存。
 * 没连机器或新建材料时不受此限制。
 */
export function canSubmitMaterialModalSave({ isEditing = false, hasConnectedMachine = false, saveTarget = "" } = {}) {
  if (!isEditing || !hasConnectedMachine) return true;
  return saveTarget === "machine" || saveTarget === "library";
}

/** 把编辑上下文的激光/雕刻模式映射为机器材料表的 `mode`（`raster | outline | cut | photo`）。 */
export function resolveMachineTargetMode({ machineMode = "", laserMode = "engrave", engravingMode = "raster" } = {}) {
  const explicit = String(machineMode ?? "").trim().toLowerCase();
  if (VALID_MACHINE_MODES.has(explicit)) return explicit;
  if (laserMode === "cut" || engravingMode === "cut") return "cut";
  if (engravingMode === "outline") return "outline";
  return "raster";
}

/** 构造 `POST /api/machines { action: "set_material_params" }` 请求体；非法参数返回 `{ error }`。 */
export function buildMachineMaterialSetPayload({
  target = "",
  material = "",
  thickness = "",
  mode = "",
  laserMode = "engrave",
  engravingMode = "raster",
  laserMaxPower,
  powerPercent,
  feedRate,
  passes = 1,
  lineIntervalMm = null,
  midtoneGamma = null,
  source = "manual",
} = {}) {
  const trimmedTarget = String(target ?? "").trim();
  const trimmedMat = String(material ?? "").trim();
  if (!trimmedTarget) return { error: "缺少当前连接的机器地址" };
  if (!trimmedMat) return { error: "材料名称不能为空" };
  const resolvedMode = resolveMachineTargetMode({ machineMode: mode, laserMode, engravingMode });
  const surface = isSurfaceKey(thickness);
  if (surface && resolvedMode === "cut") {
    return { error: "表面通用条目只存雕刻参数，切割请按真实厚度保存" };
  }
  const thickNum = Number(thickness);
  if (!surface && (!Number.isFinite(thickNum) || thickNum <= 0)) {
    return { error: "厚度必须是大于 0 的数字" };
  }
  const maxPowerScale = laserMaxPower != null
    ? Math.round(Number(laserMaxPower))
    : Math.round((Number(powerPercent) / 100) * 1000);
  if (!Number.isFinite(maxPowerScale) || maxPowerScale < 0 || maxPowerScale > 1000) {
    return { error: "激光功率须在 0 ~ 100% 之间" };
  }
  const feedNum = Math.round(Number(feedRate));
  if (!Number.isFinite(feedNum) || feedNum < 1) {
    return { error: "进给速度须至少为 1 mm/min" };
  }
  const passesNum = Math.round(Number(passes));
  if (!Number.isInteger(passesNum) || passesNum < 1 || passesNum > 100) {
    return { error: "加工遍数须为 1 ~ 100 的整数" };
  }
  const params = {
    laser_max_power: maxPowerScale,
    feed_rate: feedNum,
    passes: passesNum,
  };
  if (lineIntervalMm != null && lineIntervalMm !== "") {
    const intervalNum = Number(lineIntervalMm);
    if (Number.isFinite(intervalNum) && intervalNum > 0) {
      params.line_interval_mm = intervalNum;
    }
  }
  if (resolvedMode === "photo" && midtoneGamma != null && midtoneGamma !== "") {
    const gammaNum = Number(midtoneGamma);
    if (Number.isFinite(gammaNum) && gammaNum >= 0.4 && gammaNum <= 2.5) {
      params.midtone_gamma = Math.round(gammaNum * 1000) / 1000;
    }
  }
  return {
    payload: {
      action: "set_material_params",
      target: trimmedTarget,
      material: trimmedMat,
      ...(surface ? { surface: true } : { thickness_mm: thickNum }),
      mode: resolvedMode,
      params,
      source: source || "manual",
    },
  };
}

/** 构造 `POST /api/machines { action: "clear_material_params" }` 请求体；非法参数返回 `{ error }`。 */
export function buildMachineMaterialClearPayload({ target = "", material = "", thickness = "", mode = "" } = {}) {
  const trimmedTarget = String(target ?? "").trim();
  const trimmedMat = String(material ?? "").trim();
  const normMode = String(mode ?? "").trim().toLowerCase();
  if (!trimmedTarget) return { error: "缺少当前连接的机器地址" };
  if (!trimmedMat) return { error: "材料名称不能为空" };
  if (!VALID_MACHINE_MODES.has(normMode)) return { error: "未知的材料用途模式" };
  const surface = isSurfaceKey(thickness);
  if (surface && normMode === "cut") {
    return { error: "表面通用条目没有切割参数" };
  }
  const thickNum = Number(thickness);
  if (!surface && (!Number.isFinite(thickNum) || thickNum <= 0)) {
    return { error: "厚度必须是大于 0 的数字" };
  }
  return {
    payload: {
      action: "clear_material_params",
      target: trimmedTarget,
      material: trimmedMat,
      ...(surface ? { surface: true } : { thickness_mm: thickNum }),
      mode: normMode,
    },
  };
}
