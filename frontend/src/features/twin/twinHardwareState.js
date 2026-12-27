// 数字孪生硬件通道一致性、连接参数、外设与安全开关状态判定。
import { connectedTargetMismatch, describeConnectedTargetKey } from "../../shared/device/deviceConnection.js";
import { YISU_V1_PROFILE } from "./twinWorkspace.js";

export function buildTwinConnectionPayload({
  mode = "network",
  port = "",
  baudrate = 115200,
  networkHost = "",
  telnetPort = 23,
} = {}) {
  if (mode === "serial") {
    return {
      connection_mode: "serial",
      port,
      baudrate: Number(baudrate) || 115200,
    };
  }
  const parsedTelnetPort = Number(telnetPort) || 23;
  return {
    connection_mode: "network",
    network_host: networkHost,
    host: networkHost,
    network_telnet_port: parsedTelnetPort,
    telnet_port: parsedTelnetPort,
  };
}

/**
 * 判断数字孪生页当前是否允许切换回内置演示刀路：
 * 有任务正在发送或运行中时禁止切回演示刀路，以免清空 `selectedWorkflowId` / `jobSendResult` 导致急停丢失原任务通道。
 */
export function canResetTwinToDemo({ jobStatus = "", jobSendResult = null } = {}) {
  return !(jobStatus === "sending" || jobStatus === "running" || Boolean(jobSendResult?.running));
}

/**
 * 判断机台是否具备有效 Z 轴（2026-11-26 r65）：
 * - FluidNC 返回 `features.axes` 时，直接以其中是否包含 `"z"` 为准；
 * - 未返回 `features.axes`（经典 GRBL 或未握手）时，退回原有行程与实时坐标启发式判断。
 */
export function resolveTwinHasZAxis({
  workspace = null,
  machineLimits = null,
  machineFeatures = null,
  telemetry = null,
} = {}) {
  if (Array.isArray(machineFeatures?.axes)) {
    return machineFeatures.axes.some((axis) => String(axis || "").trim().toLowerCase() === "z");
  }
  return (
    (Boolean(workspace?.hasHardwareLimits)
      && Number(machineLimits?.z_travel_mm) > 0
      && Number(machineLimits?.z_travel_mm) !== YISU_V1_PROFILE.zTravelMm)
    || Math.abs(Number(telemetry?.wpos?.z) || 0) > 1e-4
    || Math.abs(Number(telemetry?.mpos?.z) || 0) > 1e-4
  );
}

/**
 * 判断 FluidNC `speed_map` 是否为线性的 `0=0% ... <max>=100%`：
 * 要求至少 2 个点、首点 `0=0%`、末点 `<max>=100%`（`max > 0`）、转速严格递增，且各点百分比与线性比例误差不超过 0.05%。
 */
export function isLinearSpeedMap(rawSpeedMap) {
  if (typeof rawSpeedMap !== "string") return true;
  const cleaned = rawSpeedMap.trim().replace(/^["']|["']$/g, "").trim();
  if (!cleaned) return true;
  const tokens = cleaned.split(/\s+/).filter(Boolean);
  if (tokens.length < 2) return false;
  const points = [];
  for (const token of tokens) {
    const match = /^([+-]?\d+(?:\.\d+)?)=([+-]?\d+(?:\.\d+)?)%$/.exec(token);
    if (!match) return false;
    const speed = Number(match[1]);
    const pct = Number(match[2]);
    if (!Number.isFinite(speed) || !Number.isFinite(pct)) return false;
    points.push({ speed, pct });
  }
  if (Math.abs(points[0].speed) > 1e-6 || Math.abs(points[0].pct) > 0.05) return false;
  const last = points[points.length - 1];
  if (!(last.speed > 0) || Math.abs(last.pct - 100) > 0.05) return false;
  for (let i = 1; i < points.length; i += 1) {
    if (!(points[i].speed > points[i - 1].speed)) return false;
    const expectedPct = (points[i].speed / last.speed) * 100;
    if (Math.abs(points[i].pct - expectedPct) > 0.05) return false;
  }
  return true;
}

export const NONLINEAR_SPEED_MAP_WARNING =
  "固件 speed_map 非线性，MOSS 按 $30 线性换算的功率百分比与实际出光可能不一致";

/** 提取 FluidNC 固件上报的气泵接线状态与 `speed_map` 展示摘要（仅展示，不改功率换算）。 */
export function describeMachinePeripherals(machineFeatures) {
  if (!machineFeatures || typeof machineFeatures !== "object") return null;
  const airCap = machineFeatures.air_assist && typeof machineFeatures.air_assist === "object"
    ? machineFeatures.air_assist
    : null;
  const hasAirField = typeof machineFeatures.has_air_assist === "boolean" || Boolean(airCap);
  const speedMap = typeof machineFeatures.speed_map === "string" && machineFeatures.speed_map.trim()
    ? machineFeatures.speed_map.trim()
    : "";
  if (!hasAirField && !speedMap) return null;
  let airAssistLabel = null;
  if (airCap?.state === "present") {
    const cmd = typeof airCap.command === "string" ? airCap.command.trim().toUpperCase() : "";
    airAssistLabel = cmd === "M7" || cmd === "M8" ? `已接线 (${cmd})` : "已接线";
  } else if (airCap?.state === "absent") {
    airAssistLabel = "未接线";
  } else if (airCap?.state === "unknown") {
    airAssistLabel = "未知";
  } else if (typeof machineFeatures.has_air_assist === "boolean") {
    airAssistLabel = machineFeatures.has_air_assist ? "已接线" : "未接线";
  }
  return {
    airAssistLabel,
    speedMap: speedMap || null,
    speedMapWarning: speedMap && !isLinearSpeedMap(speedMap) ? NONLINEAR_SPEED_MAP_WARNING : "",
  };
}

/**
 * 根据后端 `/api/connection/check` 确实提供的 `features.{has_door, has_estop_or_fault_pin}` 与实时 `<...|Pn:...>` 报告，
 * 计算数字孪生“限位与安全开关”状态：
 * - 未连接、经典 GRBL 或旧后端未返回完整 `features` 时，`state` 记为 `"unknown"`；
 * - 后端未解析限位开关引脚，绝不给出“无限位或控制开关”这类否定判断。
 */
export function resolveTwinSafetySwitchStatus({ telemetry = null, machineFeatures = null } = {}) {
  const hasDoorField = typeof machineFeatures?.has_door === "boolean";
  const hasEstopField = typeof machineFeatures?.has_estop_or_fault_pin === "boolean";
  const configured = [];
  if (machineFeatures?.has_door === true) configured.push("安全门");
  if (machineFeatures?.has_estop_or_fault_pin === true) configured.push("急停/故障输入");

  const featuresKnown = hasDoorField && hasEstopField;
  if (!telemetry?.online) {
    return {
      state: featuresKnown || configured.length > 0 ? "idle" : "unknown",
      text: "尚未读取控制器状态",
    };
  }
  if (configured.length > 0) {
    return {
      state: "ok",
      text: `${configured.join("、")}正常 · 当前无触发信号`,
    };
  }
  if (!featuresKnown) {
    return {
      state: "unknown",
      text: "开关配置未知 · 当前无触发信号",
    };
  }
  return {
    state: "unknown",
    text: "未配置安全门或急停输入 · 当前无触发信号",
  };
}

/**
 * 判定数字孪生当前所选通道是否与实际已连接设备一致（C1-1，safety.md）：
 * - 未连接或所选通道与已连接目标不一致时，`channelConnected` 为 `false`：
 *   不将另一通道的 `features` / `liveStatus.raw` 喂入实时坐标与外设，
 *   并禁止向未握手通道发 `/api/safe-action {action:"status"}`（防止反复打开未连接串口触发 DTR 复位）。
 */
export function resolveTwinChannelSyncState(connectionStatus, form) {
  const connected = connectionStatus?.connected === true;
  if (!connected) {
    return {
      channelConnected: false,
      mismatchTargetKey: "",
      canSampleTelemetry: false,
      showPeripherals: false,
      liveFeatures: null,
      liveStatusRaw: "",
      reason: "所选通道未连接",
    };
  }
  const mismatchKey = connectedTargetMismatch(connectionStatus, form);
  if (mismatchKey) {
    const elsewhere = describeConnectedTargetKey(mismatchKey);
    return {
      channelConnected: false,
      mismatchTargetKey: mismatchKey,
      canSampleTelemetry: false,
      showPeripherals: false,
      liveFeatures: null,
      liveStatusRaw: "",
      reason: `所选通道未连接（当前连着的是${elsewhere.modeLabel} ${elsewhere.targetText}）`,
    };
  }
  return {
    channelConnected: true,
    mismatchTargetKey: "",
    canSampleTelemetry: true,
    showPeripherals: true,
    liveFeatures: connectionStatus?.features || null,
    liveStatusRaw: typeof connectionStatus?.liveStatus?.raw === "string" ? connectionStatus.liveStatus.raw : "",
    reason: "",
  };
}
