// 设备连接参数的本机存储（2026-11-21 第三批重构 3B）：工作台、材料实验室、数字孪生、创作画板与 AI 预览
// 以前各自手写同一组 localStorage 键，这里收口成一处。
//
// - 工作台一组（`laser-forge-*`）：雕刻工作台与材料实验室共用，数字孪生只读；
// - 创作画板一组（`laserLab.*`）：画板自己的记忆，没填时回退工作台那一组（见 drawConnection.js）。
// 存储被禁用或读写抛错时逐项退回默认值 / 静默跳过，页面照常工作，急停路径也不会因此中断。

import { hasDesktopSession, isReadOnlyReferenceClient, isRemoteMode, isTauriHost } from "./authSession.js";
import { detectClientOs } from "./platform.js";
import { normalizeLiveMachineStatus } from "./state/hardwareStatus.js";

/** 连接表单字段 → 工作台存储键。 */
export const WORKBENCH_CONNECTION_KEYS = Object.freeze({
  connection_mode: "laser-forge-conn-mode",
  network_host: "laser-forge-host",
  network_telnet_port: "laser-forge-telnet-port",
  port: "laser-forge-serial-port",
  baudrate: "laser-forge-baud",
});

/** 连接表单字段 → 创作画板存储键（旧版独立存储，读取时作迁移回退，统一写入时自动清理以避免两处各存一份）。 */
export const DRAW_CONNECTION_KEYS = Object.freeze({
  connection_mode: "laserLab.connection_mode",
  network_host: "laserLab.network_host",
  network_telnet_port: "laserLab.network_telnet_port",
  port: "laserLab.port",
  baudrate: "laserLab.baudrate",
});

export const DEFAULT_TELNET_PORT = "23";
export const DEFAULT_BAUDRATE = "115200";
export const SERIAL_BAUDRATES = Object.freeze([
  9600,
  19200,
  38400,
  57600,
  115200,
  230400,
  250000,
  460800,
  921600,
]);
export const DEVICE_CONNECTION_EVENT = "moss:device-connection";
export const MACHINE_MOTION_KEY = "moss.machineMotion.v1";
export const MACHINE_MOTION_EVENT = "moss:machine-motion";
export const WORKSPACE_LIMITS_KEY = "moss_yisu_workspace_limits_v1";
export const WORKSPACE_LIMITS_EVENT = "moss:workspace-limits";
export const MACHINE_FEATURES_KEY = "moss.machineFeatures.v1";
export const MACHINE_FEATURES_EVENT = "moss:machine-features";
export const MAX_SAVED_TARGETS = 16;
export const DEFAULT_XY_TRAVEL_MM = 100;
export const DEFAULT_Z_TRAVEL_MM = 20;
export const MAX_XY_TRAVEL_MM = 2000;
export const MAX_Z_TRAVEL_MM = 500;
export const DEVICE_LOG_EVENT = "moss:device-log";

const HANDSHAKE_META_SYMBOL = Symbol("mossHandshakeMeta");

const USE_DEFAULT_STORAGE = Symbol("defaultStorage");
let sessionFallbackForm = null;
let backendWorkspaceManualReader = null;
const recentDeviceLogs = [];
const MAX_BUFFERED_DEVICE_LOGS = 50;

/** 供 machineProfileSync.js 注入后端权威手填行程读取器（避免循环依赖）。 */
export function registerBackendWorkspaceManualReader(reader) {
  backendWorkspaceManualReader = typeof reader === "function" ? reader : null;
}

export function emitDeviceLog(tag, message, level = "info") {
  const entry = {
    time: new Date().toLocaleTimeString(),
    tag: String(tag || "DEVICE"),
    message: String(message || ""),
    level: String(level || "info"),
  };
  recentDeviceLogs.push(entry);
  if (recentDeviceLogs.length > MAX_BUFFERED_DEVICE_LOGS) {
    recentDeviceLogs.splice(0, recentDeviceLogs.length - MAX_BUFFERED_DEVICE_LOGS);
  }
  try {
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(new CustomEvent(DEVICE_LOG_EVENT, { detail: entry }));
    }
  } catch (_error) {
    // 非浏览器环境忽略事件广播
  }
  return entry;
}

export function readBufferedDeviceLogs() {
  return [...recentDeviceLogs];
}

export function clearBufferedDeviceLogs() {
  recentDeviceLogs.length = 0;
}

function clampTravel(val, min, max, fallback) {
  const num = Number(val);
  if (!Number.isFinite(num) || num <= 0) return fallback;
  return Math.min(max, Math.max(min, num));
}

function isStorageLike(candidate) {
  return Boolean(
    candidate
    && typeof candidate === "object"
    && (typeof candidate.getItem === "function" || typeof candidate.setItem === "function"),
  );
}

/**
 * 规范化串口名（与后端 `laser_device::normalize_serial_port` 一致）：
 * 仅剥离 Windows `\\.\` 前缀并将 `comN` 转为大写 `COMN`；macOS / Linux 串口路径区分大小写，原样保留。
 */
export function normalizeSerialPort(port) {
  const trimmed = String(port ?? "").trim();
  if (!trimmed) return "";
  const stripped = trimmed.startsWith("\\\\.\\") ? trimmed.slice(4) : trimmed;
  if (/^com\d+$/i.test(stripped)) {
    return `COM${stripped.slice(3)}`;
  }
  return trimmed;
}

/** 规范化网络主机（去首尾空白与 IPv6 方括号并转小写，供比对与按需拼装）。 */
export function normalizeNetworkHost(host) {
  return String(host ?? "").trim().replace(/^\[+/, "").replace(/\]+$/, "").toLowerCase();
}

/** 目标键里的网络主机段：IPv6 保留单层方括号 `[<ipv6小写>]`，与 RFC 3986 及后端一致。 */
export function formatNetworkTargetHost(host) {
  const bare = normalizeNetworkHost(host);
  if (!bare) return "";
  return bare.includes(":") ? `[${bare}]` : bare;
}

function parseNetworkTargetRest(rest) {
  const s = String(rest ?? "").trim();
  if (!s) return { host: "", port: null };
  if (s.startsWith("[")) {
    const closeIdx = s.lastIndexOf("]");
    if (closeIdx <= 0) return null;
    const host = normalizeNetworkHost(s.slice(1, closeIdx));
    if (!host || /[[\]\s]/.test(host)) return null;
    const tail = s.slice(closeIdx + 1).trim();
    if (!tail) return { host, port: null };
    if (!tail.startsWith(":")) return null;
    const portStr = tail.slice(1).trim();
    if (!/^\d+$/.test(portStr)) return null;
    const num = Number(portStr);
    if (!Number.isFinite(num) || num <= 0 || num > 65535) return null;
    return { host, port: Math.round(num) };
  }
  const firstColon = s.indexOf(":");
  const lastColon = s.lastIndexOf(":");
  if (firstColon === -1) {
    return { host: normalizeNetworkHost(s), port: null };
  }
  if (firstColon !== lastColon) {
    // 无方括号且含多个冒号的旧键按“无端口 IPv6”处理，不把末段拆成端口
    return { host: normalizeNetworkHost(s), port: null };
  }
  const host = normalizeNetworkHost(s.slice(0, firstColon));
  const portStr = s.slice(firstColon + 1).trim();
  if (!/^\d+$/.test(portStr)) return null;
  const num = Number(portStr);
  if (!Number.isFinite(num) || num <= 0 || num > 65535) return null;
  return { host, port: Math.round(num) };
}

/** 规范化 `serial:<port>:<baud>` / `network:<host>:<port>` 目标键字符串。 */
export function normalizeTargetKey(raw) {
  const trimmed = String(raw ?? "").trim();
  if (!trimmed) return "";
  const firstColon = trimmed.indexOf(":");
  if (firstColon <= 0) return trimmed;
  const mode = trimmed.slice(0, firstColon).toLowerCase();
  if (mode === "serial") {
    const lastColon = trimmed.lastIndexOf(":");
    if (lastColon <= firstColon) return trimmed;
    const addr = trimmed.slice(firstColon + 1, lastColon);
    const num = Number(trimmed.slice(lastColon + 1).trim());
    if (!Number.isFinite(num) || num <= 0) return trimmed;
    const port = normalizeSerialPort(addr);
    return `serial:${port}:${Math.round(num)}`;
  }
  if (mode === "network") {
    const parsed = parseNetworkTargetRest(trimmed.slice(firstColon + 1));
    if (!parsed) return trimmed;
    const formattedHost = formatNetworkTargetHost(parsed.host);
    if (!formattedHost) return "";
    return parsed.port !== null ? `network:${formattedHost}:${parsed.port}` : `network:${formattedHost}`;
  }
  return trimmed;
}

/**
 * 规范化当前连接目标键（串口 `serial:<port>:<baud>`，网络 `network:<host>:<telnetPort>`，IPv6 保留单层方括号；未填目标返回 `""`）。
 * 与后端 `machine_profiles::validate_target_key` 规则一致，用于将探测或手填机器档案严格绑定到同一设备。
 */
export function connectionTargetKey(form) {
  if (typeof form === "string") return normalizeTargetKey(form);
  if (!form || typeof form !== "object") return "";
  const mode = form.connection_mode === "serial" ? "serial" : "network";
  if (mode === "serial") {
    const port = normalizeSerialPort(form.port);
    if (!port) return "";
    const baud = Number(form.baudrate) || Number(DEFAULT_BAUDRATE);
    return `serial:${port}:${baud}`;
  }
  const host = formatNetworkTargetHost(form.network_host);
  if (!host) return "";
  const telnet = Number(form.network_telnet_port) || Number(DEFAULT_TELNET_PORT);
  return `network:${host}:${telnet}`;
}

function validAxisValue(val, min, max) {
  const num = Number(val);
  if (val === null || val === undefined || val === "" || !Number.isFinite(num) || num <= 0) {
    return undefined;
  }
  return Math.min(max, Math.max(min, num));
}

function normalizeAxisTriple(raw) {
  if (!raw || typeof raw !== "object") return {};
  const out = {};
  const x = validAxisValue(raw.x ?? raw.x_travel_mm, 20, MAX_XY_TRAVEL_MM);
  const y = validAxisValue(raw.y ?? raw.y_travel_mm, 20, MAX_XY_TRAVEL_MM);
  const z = validAxisValue(raw.z ?? raw.z_travel_mm, 5, MAX_Z_TRAVEL_MM);
  if (x !== undefined) out.x = x;
  if (y !== undefined) out.y = y;
  if (z !== undefined) out.z = z;
  return out;
}

function pruneTargetMap(targets, maxCount = MAX_SAVED_TARGETS) {
  const entries = Object.entries(targets || {}).filter(([k]) => Boolean(String(k || "").trim()));
  if (entries.length <= maxCount) {
    return Object.fromEntries(entries);
  }
  entries.sort((a, b) => (Number(a[1]?.updated_at) || 0) - (Number(b[1]?.updated_at) || 0));
  return Object.fromEntries(entries.slice(entries.length - maxCount));
}

function nextUpdatedAt(targets) {
  let maxTs = Date.now();
  for (const entry of Object.values(targets || {})) {
    const ts = Number(entry?.updated_at) || 0;
    if (ts >= maxTs) maxTs = ts + 1;
  }
  return maxTs;
}

function normalizeDeviceIdentity(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const out = {};
  if (typeof raw.firmware === "string" && raw.firmware.trim()) out.firmware = raw.firmware.trim();
  if (typeof raw.version === "string" && raw.version.trim()) out.version = raw.version.trim();
  const machineName = raw.machine_name ?? raw.machine;
  if (typeof machineName === "string" && machineName.trim()) out.machine_name = machineName.trim();
  return Object.keys(out).length ? out : null;
}

export function formatDeviceIdentity(identity) {
  const clean = normalizeDeviceIdentity(identity);
  if (!clean) return "";
  const head = [clean.firmware, clean.version]
    .filter(Boolean)
    .reduce((acc, part) => (acc.includes(part) ? acc : `${acc ? `${acc} ` : ""}${part}`), "");
  if (head && clean.machine_name) return `${head} (${clean.machine_name})`;
  return head || clean.machine_name || "";
}

export function isSameDeviceIdentity(a, b) {
  const ia = normalizeDeviceIdentity(a);
  const ib = normalizeDeviceIdentity(b);
  if (!ia || !ib) return true;
  return (
    (ia.firmware || "") === (ib.firmware || "")
    && (ia.version || "") === (ib.version || "")
    && (ia.machine_name || "") === (ib.machine_name || "")
  );
}

function formatTargetAddressFromKey(targetKey) {
  const key = String(targetKey || "").trim();
  if (key.startsWith("network:")) return key.slice("network:".length);
  if (key.startsWith("serial:")) {
    const rest = key.slice("serial:".length);
    const colonIdx = rest.lastIndexOf(":");
    return colonIdx > 0 ? rest.slice(0, colonIdx) : rest;
  }
  return key;
}

function normalizeSafetyMeta(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const out = {};
  if (raw.probed === true) out.probed = true;
  if (typeof raw.soft_limits_enabled === "boolean" || raw.soft_limits_enabled === null) {
    out.soft_limits_enabled = raw.soft_limits_enabled;
  }
  if (typeof raw.homing_enabled === "boolean" || raw.homing_enabled === null) {
    out.homing_enabled = raw.homing_enabled;
  }
  return Object.keys(out).length ? out : null;
}

/** 将后端 `laser_machine_profiles` 里的手填运动参数叠加到本地固件运动参数缓存上（C1-7 供广播与读取共用）。 */
export function overlayBackendManualMotion(localStore, backendProfiles) {
  const localTargets = localStore?.targets && typeof localStore.targets === "object" ? localStore.targets : {};
  const profTargets = backendProfiles?.targets && typeof backendProfiles.targets === "object" ? backendProfiles.targets : {};
  const allKeys = new Set([...Object.keys(localTargets), ...Object.keys(profTargets)]);
  const merged = {};
  for (const key of allKeys) {
    const local = localTargets[key];
    const prof = profTargets[key];
    const motion = {
      ...(local?.motion && typeof local.motion === "object" ? local.motion : {}),
      ...(prof?.manual_motion && typeof prof.manual_motion === "object" ? prof.manual_motion : {}),
    };
    if (!Object.keys(motion).length) continue;
    merged[key] = {
      motion,
      updated_at: Math.max(Number(local?.updated_at) || 0, Number(prof?.updated_at) || 0),
    };
  }
  return { targets: merged };
}

function clearMachineMotionForTargetKey(targetKey, storage, { isDefaultStorage = false } = {}) {
  const canonicalKey = normalizeTargetKey(targetKey);
  if (!canonicalKey) return;
  try {
    const raw = storage?.getItem?.(MACHINE_MOTION_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw);
    if (!parsed?.targets || typeof parsed.targets !== "object" || Array.isArray(parsed.targets)) return;
    let removed = false;
    const nextTargets = {};
    for (const [k, v] of Object.entries(parsed.targets)) {
      if (normalizeTargetKey(k) === canonicalKey) {
        removed = true;
        continue;
      }
      nextTargets[k] = v;
    }
    if (!removed) return;
    const nextStore = { targets: nextTargets };
    storage?.setItem?.(MACHINE_MOTION_KEY, JSON.stringify(nextStore));
    let broadcast = nextStore;
    if (isDefaultStorage && backendWorkspaceManualReader) {
      const backendProfiles = backendWorkspaceManualReader();
      if (backendProfiles) {
        broadcast = overlayBackendManualMotion(nextStore, backendProfiles);
      }
    }
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(new CustomEvent(MACHINE_MOTION_EVENT, { detail: broadcast }));
    }
  } catch (_error) {
    // ignore storage errors
  }
}

function defaultWorkspaceLimits(targetKey = "") {
  return {
    x_travel_mm: DEFAULT_XY_TRAVEL_MM,
    y_travel_mm: DEFAULT_XY_TRAVEL_MM,
    z_travel_mm: DEFAULT_Z_TRAVEL_MM,
    sources: { x: "default", y: "default", z: "default" },
    hardware: { x: null, y: null, z: null },
    manual_values: { x: null, y: null, z: null },
    identity: null,
    safety: null,
    identity_changed_notice: "",
    has_manual: false,
    has_hardware: false,
    from_hardware: false,
    manual: false,
    target_key: targetKey,
  };
}

function parseWorkspaceLimitsStoreObject(parsed) {
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { targets: {} };
  }
  if (parsed.targets && typeof parsed.targets === "object" && !Array.isArray(parsed.targets)) {
    const rawEntries = [];
    for (const [rawKey, item] of Object.entries(parsed.targets)) {
      const key = normalizeTargetKey(rawKey);
      if (!key || !item || typeof item !== "object") continue;
      const hardware = normalizeAxisTriple(item.hardware);
      const manual = normalizeAxisTriple(item.manual);
      const identity = normalizeDeviceIdentity(item.identity);
      const safety = normalizeSafetyMeta(item.safety);
      if (!Object.keys(hardware).length && !Object.keys(manual).length && !identity && !safety) continue;
      const updatedAt = Number.isFinite(Number(item.updated_at)) ? Number(item.updated_at) : 0;
      const entry = { hardware, manual, updated_at: updatedAt };
      if (identity) entry.identity = identity;
      if (safety) entry.safety = safety;
      rawEntries.push({
        rawKey: String(rawKey || "").trim(),
        key,
        isCanonical: String(rawKey || "").trim() === key,
        entry,
      });
    }
    rawEntries.sort((a, b) =>
      (a.entry.updated_at - b.entry.updated_at)
      || (Number(a.isCanonical) - Number(b.isCanonical))
      || a.rawKey.localeCompare(b.rawKey),
    );
    const normalized = {};
    for (const { key, entry } of rawEntries) {
      const prev = normalized[key];
      if (!prev) {
        normalized[key] = entry;
      } else {
        const merged = {
          hardware: { ...prev.hardware, ...entry.hardware },
          manual: { ...prev.manual, ...entry.manual },
          updated_at: Math.max(prev.updated_at || 0, entry.updated_at || 0),
        };
        if (entry.identity || prev.identity) merged.identity = entry.identity || prev.identity;
        if (entry.safety || prev.safety) merged.safety = entry.safety || prev.safety;
        normalized[key] = merged;
      }
    }
    return { targets: pruneTargetMap(normalized) };
  }
  // 兼容旧格式单条记录：有 target_key 的按原来源迁移到对应槽位，没有 target_key 的直接丢弃
  const legacyKey = typeof parsed.target_key === "string" ? parsed.target_key.trim() : "";
  if (!legacyKey) {
    return { targets: {} };
  }
  const axes = normalizeAxisTriple(parsed);
  if (!Object.keys(axes).length) {
    return { targets: {} };
  }
  if (parsed.manual) {
    return { targets: { [legacyKey]: { hardware: {}, manual: axes, updated_at: 1 } } };
  }
  if (parsed.from_hardware) {
    return { targets: { [legacyKey]: { hardware: axes, manual: {}, updated_at: 1 } } };
  }
  return { targets: {} };
}

/** 直接读取本机 localStorage 里的原始工作区行程缓存（不含后端合并）。 */
export function readRawLocalWorkspaceLimitsStore(storage = defaultStorage()) {
  try {
    const raw = storage?.getItem?.(WORKSPACE_LIMITS_KEY);
    if (!raw) return { targets: {} };
    return parseWorkspaceLimitsStoreObject(JSON.parse(raw));
  } catch (_error) {
    return { targets: {} };
  }
}

function overlayBackendManualTravel(localStore, backendProfiles) {
  const localTargets = localStore?.targets && typeof localStore.targets === "object" ? localStore.targets : {};
  const profTargets = backendProfiles?.targets && typeof backendProfiles.targets === "object" ? backendProfiles.targets : {};
  const allKeys = new Set([...Object.keys(localTargets), ...Object.keys(profTargets)]);
  const merged = {};
  for (const key of allKeys) {
    const local = localTargets[key];
    const prof = profTargets[key];
    const hardware = local?.hardware && typeof local.hardware === "object" ? { ...local.hardware } : {};
    const manual = {};
    if (prof?.manual_travel) {
      if (prof.manual_travel.x_travel_mm !== undefined) manual.x = prof.manual_travel.x_travel_mm;
      if (prof.manual_travel.y_travel_mm !== undefined) manual.y = prof.manual_travel.y_travel_mm;
      if (prof.manual_travel.z_travel_mm !== undefined) manual.z = prof.manual_travel.z_travel_mm;
    }
    const identity = local?.identity || null;
    const safety = local?.safety || null;
    if (!Object.keys(hardware).length && !Object.keys(manual).length && !identity && !safety) continue;
    const entry = {
      hardware,
      manual,
      updated_at: Math.max(Number(local?.updated_at) || 0, Number(prof?.updated_at) || 0),
    };
    if (identity) entry.identity = identity;
    if (safety) entry.safety = safety;
    merged[key] = entry;
  }
  return { targets: pruneTargetMap(merged) };
}

/** 读取按 `target_key` 分桶保存的机器行程映射（最多保留 16 个目标；后端同步后 manual 以后端为准）。 */
export function readWorkspaceLimitsStore(storage = USE_DEFAULT_STORAGE) {
  const isDefault = storage === USE_DEFAULT_STORAGE;
  const resolved = isDefault ? defaultStorage() : storage;
  const localStore = readRawLocalWorkspaceLimitsStore(resolved);
  if (isDefault && backendWorkspaceManualReader) {
    const backendProfiles = backendWorkspaceManualReader();
    if (backendProfiles) {
      return overlayBackendManualTravel(localStore, backendProfiles);
    }
  }
  return localStore;
}

function persistWorkspaceLimitsStore(store, storage, { isDefaultStorage = false, skipBackendOverlay = false } = {}) {
  const clean = { targets: pruneTargetMap(store?.targets || {}) };
  try {
    storage?.setItem?.(WORKSPACE_LIMITS_KEY, JSON.stringify(clean));
  } catch (_error) {
    // 存储受限时仅在当前会话广播
  }
  let broadcast = clean;
  if (isDefaultStorage && !skipBackendOverlay && backendWorkspaceManualReader) {
    const backendProfiles = backendWorkspaceManualReader();
    if (backendProfiles) {
      broadcast = overlayBackendManualTravel(clean, backendProfiles);
    }
  }
  try {
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(new CustomEvent(WORKSPACE_LIMITS_EVENT, { detail: broadcast }));
    }
  } catch (_error) {
    // 非浏览器环境忽略事件广播
  }
  return broadcast;
}

/**
 * 按当前连接目标解析有效机器行程：同一目标逐轴按“手填 → 固件 → 默认（100/100/20 mm）”取值，
 * 并返回每轴来源（`manual` / `hardware` / `default`）与原始固件/手填槽位供界面展示。
 */
export function resolveWorkspaceLimitsForTarget(storeOrLimits, target) {
  const expectedKey = connectionTargetKey(target);
  if (!expectedKey) {
    return defaultWorkspaceLimits("");
  }
  const store = isStorageLike(storeOrLimits)
    ? readWorkspaceLimitsStore(storeOrLimits)
    : parseWorkspaceLimitsStoreObject(storeOrLimits);
  const entry = store.targets[expectedKey];
  if (!entry) {
    return defaultWorkspaceLimits(expectedKey);
  }
  const hw = entry.hardware || {};
  const man = entry.manual || {};
  const pickAxis = (axis, fallback) => {
    if (man[axis] !== undefined) return { value: man[axis], source: "manual" };
    if (hw[axis] !== undefined) return { value: hw[axis], source: "hardware" };
    return { value: fallback, source: "default" };
  };
  const rx = pickAxis("x", DEFAULT_XY_TRAVEL_MM);
  const ry = pickAxis("y", DEFAULT_XY_TRAVEL_MM);
  const rz = pickAxis("z", DEFAULT_Z_TRAVEL_MM);
  const sources = { x: rx.source, y: ry.source, z: rz.source };
  const hasManual = sources.x === "manual" || sources.y === "manual" || sources.z === "manual";
  const hasHardware = hw.x !== undefined || hw.y !== undefined || hw.z !== undefined;
  return {
    x_travel_mm: rx.value,
    y_travel_mm: ry.value,
    z_travel_mm: rz.value,
    sources,
    hardware: { x: hw.x ?? null, y: hw.y ?? null, z: hw.z ?? null },
    manual_values: { x: man.x ?? null, y: man.y ?? null, z: man.z ?? null },
    identity: normalizeDeviceIdentity(entry.identity),
    safety: normalizeSafetyMeta(entry.safety),
    identity_changed_notice: "",
    has_manual: hasManual,
    has_hardware: hasHardware,
    from_hardware: sources.x === "hardware" || sources.y === "hardware" || sources.z === "hardware",
    manual: hasManual,
    target_key: expectedKey,
  };
}

/** 读取本机保存的雕刻机行程：传入 `target` 时返回该目标的解析结果，省略时返回完整存储映射 `{ targets }`。 */
export function readWorkspaceLimits(storage = USE_DEFAULT_STORAGE, target = undefined) {
  const store = readWorkspaceLimitsStore(storage);
  if (target !== undefined) {
    return resolveWorkspaceLimitsForTarget(store, target);
  }
  return store;
}

function resolveTargetAndStorage(targetOrStorage, maybeStorage) {
  const hasStorageSecondArg = isStorageLike(targetOrStorage) && maybeStorage === undefined;
  const isDefaultStorage = !hasStorageSecondArg && (maybeStorage === undefined || maybeStorage === USE_DEFAULT_STORAGE);
  const resolvedStorage = isDefaultStorage
    ? defaultStorage()
    : hasStorageSecondArg
      ? targetOrStorage
      : maybeStorage;
  const targetKey = hasStorageSecondArg || targetOrStorage === undefined
    ? connectionTargetKey(readUnifiedConnection(resolvedStorage))
    : connectionTargetKey(targetOrStorage);
  return { resolvedStorage, targetKey, isDefaultStorage };
}

/**
 * 写入指定连接目标的手填行程（只改 `manual` 槽位，绝不覆盖固件上报的 `hardware` 值）。
 */
export function writeManualWorkspaceLimits(patch = {}, targetOrStorage = undefined, maybeStorage = undefined) {
  const { resolvedStorage, targetKey: argKey } = resolveTargetAndStorage(targetOrStorage, maybeStorage);
  const targetKey = patch?.target !== undefined
    ? connectionTargetKey(patch.target)
    : typeof patch?.target_key === "string" && patch.target_key.trim()
      ? patch.target_key.trim()
      : argKey;
  if (!targetKey) {
    return defaultWorkspaceLimits("");
  }
  const store = readWorkspaceLimitsStore(resolvedStorage);
  const prev = store.targets[targetKey] || { hardware: {}, manual: {}, updated_at: 0 };
  const nextManual = { ...(prev.manual || {}) };
  const applyAxis = (rawVal, axis, min, max) => {
    if (rawVal === undefined) return;
    if (rawVal === null || rawVal === "") {
      delete nextManual[axis];
      return;
    }
    const clamped = clampTravel(rawVal, min, max, null);
    if (clamped !== null) {
      nextManual[axis] = clamped;
    }
  };
  applyAxis(patch?.x ?? patch?.x_travel_mm, "x", 20, MAX_XY_TRAVEL_MM);
  applyAxis(patch?.y ?? patch?.y_travel_mm, "y", 20, MAX_XY_TRAVEL_MM);
  applyAxis(patch?.z ?? patch?.z_travel_mm, "z", 5, MAX_Z_TRAVEL_MM);

  const nextTargets = { ...store.targets };
  if (!Object.keys(prev.hardware || {}).length && !Object.keys(nextManual).length && !prev.identity && !prev.safety) {
    delete nextTargets[targetKey];
  } else {
    const entry = {
      hardware: { ...(prev.hardware || {}) },
      manual: nextManual,
      updated_at: nextUpdatedAt(store.targets),
    };
    if (prev.identity) entry.identity = prev.identity;
    if (prev.safety) entry.safety = prev.safety;
    nextTargets[targetKey] = entry;
  }
  const savedStore = persistWorkspaceLimitsStore({ targets: nextTargets }, resolvedStorage);
  return resolveWorkspaceLimitsForTarget(savedStore, targetKey);
}

/** 清除当前连接目标的手填行程（“恢复为固件值”），保留已读取的固件行程。 */
export function clearManualWorkspaceLimits(targetOrStorage = undefined, maybeStorage = undefined) {
  const { resolvedStorage, targetKey } = resolveTargetAndStorage(targetOrStorage, maybeStorage);
  if (!targetKey) {
    return defaultWorkspaceLimits("");
  }
  const store = readWorkspaceLimitsStore(resolvedStorage);
  const prev = store.targets[targetKey];
  if (!prev) {
    return defaultWorkspaceLimits(targetKey);
  }
  const nextTargets = { ...store.targets };
  if (!Object.keys(prev.hardware || {}).length && !prev.identity && !prev.safety) {
    delete nextTargets[targetKey];
  } else {
    const entry = {
      hardware: { ...prev.hardware },
      manual: {},
      updated_at: nextUpdatedAt(store.targets),
    };
    if (prev.identity) entry.identity = prev.identity;
    if (prev.safety) entry.safety = prev.safety;
    nextTargets[targetKey] = entry;
  }
  const savedStore = persistWorkspaceLimitsStore({ targets: nextTargets }, resolvedStorage);
  return resolveWorkspaceLimitsForTarget(savedStore, targetKey);
}

/**
 * 硬件握手成功后同步当前连接目标的固件行程、身份与软限位/回零状态：
 * - 同一目标的 `identity` 与此前记录两边都有值且不一致时，判定同地址换了机器：清空旧固件值、手填值与运动参数，并返回提示文案；
 * - 未换机时只写入该目标的 `hardware` 槽位，绝不覆盖用户已填写的 `manual` 值；
 * - 握手未报行程或某轴未报时，清空该轴 `hardware`，无手填值时自动回退默认 100/20 mm。
 */
export function syncHardwareWorkspaceLimits(
  machineLimits,
  targetOrStorage = undefined,
  maybeStorage = undefined,
  handshakeMeta = undefined,
) {
  const { resolvedStorage, targetKey, isDefaultStorage } = resolveTargetAndStorage(targetOrStorage, maybeStorage);
  if (!targetKey) {
    return defaultWorkspaceLimits("");
  }
  // 握手只写 localStorage 的 hardware / identity / safety 槽位，不把后端手填值反向写进 localStorage
  const store = readRawLocalWorkspaceLimitsStore(resolvedStorage);
  const prev = store.targets[targetKey] || { hardware: {}, manual: {}, updated_at: 0 };
  const attachedMeta = (machineLimits && typeof machineLimits === "object" && machineLimits[HANDSHAKE_META_SYMBOL]) || null;
  const metaSource = handshakeMeta && typeof handshakeMeta === "object" ? handshakeMeta : attachedMeta;

  const incomingIdentity = normalizeDeviceIdentity(metaSource?.identity ?? machineLimits?.identity);
  const prevIdentity = normalizeDeviceIdentity(prev.identity);
  const backendSwapped = metaSource?.machineSwapped === true;
  const backendSwapNotice = typeof metaSource?.machineSwapNotice === "string" ? metaSource.machineSwapNotice.trim() : "";
  const localSwapped = Boolean(prevIdentity && incomingIdentity && !isSameDeviceIdentity(prevIdentity, incomingIdentity));
  const machineSwapped = backendSwapped || localSwapped;
  let identityChangedNotice = "";
  if (machineSwapped) {
    clearMachineMotionForTargetKey(targetKey, resolvedStorage, { isDefaultStorage });
    if (backendSwapNotice) {
      identityChangedNotice = backendSwapNotice;
    } else if (prevIdentity && incomingIdentity) {
      const addr = formatTargetAddressFromKey(targetKey);
      identityChangedNotice = `检测到 ${addr} 上的机器已更换（原 ${formatDeviceIdentity(prevIdentity)} → 新 ${formatDeviceIdentity(incomingIdentity)}），已重置行程与运动参数`;
    } else {
      identityChangedNotice = "检测到同地址换了机器，已清旧档案";
    }
  }

  const nextHardware = {};
  const x = validAxisValue(machineLimits?.x_travel_mm, 20, MAX_XY_TRAVEL_MM);
  const y = validAxisValue(machineLimits?.y_travel_mm, 20, MAX_XY_TRAVEL_MM);
  const z = validAxisValue(machineLimits?.z_travel_mm, 5, MAX_Z_TRAVEL_MM);
  if (x !== undefined) nextHardware.x = x;
  if (y !== undefined) nextHardware.y = y;
  if (z !== undefined) nextHardware.z = z;

  const rawSoft = metaSource?.softLimitsEnabled !== undefined
    ? metaSource.softLimitsEnabled
    : metaSource?.soft_limits_enabled !== undefined
      ? metaSource.soft_limits_enabled
      : machineLimits?.soft_limits_enabled;
  const rawHoming = metaSource?.homingEnabled !== undefined
    ? metaSource.homingEnabled
    : metaSource?.homing_enabled !== undefined
      ? metaSource.homing_enabled
      : machineLimits?.homing_enabled;
  const hasSafetySignal = Boolean(metaSource) || typeof rawSoft === "boolean" || typeof rawHoming === "boolean";
  const nextSafety = hasSafetySignal
    ? {
        probed: true,
        soft_limits_enabled: typeof rawSoft === "boolean" ? rawSoft : null,
        homing_enabled: typeof rawHoming === "boolean" ? rawHoming : null,
      }
    : (machineSwapped ? null : normalizeSafetyMeta(prev.safety));
  const nextIdentity = incomingIdentity || (machineSwapped ? null : prevIdentity);

  const nextTargets = { ...store.targets };
  const nextManual = machineSwapped ? {} : { ...(prev.manual || {}) };
  if (!Object.keys(nextHardware).length && !Object.keys(nextManual).length && !nextIdentity && !nextSafety) {
    delete nextTargets[targetKey];
  } else {
    const entry = {
      hardware: nextHardware,
      manual: nextManual,
      updated_at: nextUpdatedAt(store.targets),
    };
    if (nextIdentity) entry.identity = nextIdentity;
    if (nextSafety) entry.safety = nextSafety;
    nextTargets[targetKey] = entry;
  }
  const savedStore = persistWorkspaceLimitsStore(
    { targets: nextTargets },
    resolvedStorage,
    { isDefaultStorage, skipBackendOverlay: machineSwapped },
  );
  const resolved = resolveWorkspaceLimitsForTarget(savedStore, targetKey);
  return {
    ...resolved,
    identity_changed_notice: identityChangedNotice,
  };
}

/**
 * r66（I1）：当前连接目标已完成过握手，且固件未完整报告 X/Y 行程、软限位确认未开启或状态未知时，
 * 返回发送确认框要展示的风险提示（不阻断发送）；其余情况返回空串。
 */
export function resolveSoftLimitSendWarning(
  targetOrStorage = undefined,
  maybeStorage = undefined,
  liveStatus = null,
) {
  const { resolvedStorage, targetKey, isDefaultStorage } = resolveTargetAndStorage(targetOrStorage, maybeStorage);
  if (!targetKey) return "";
  const store = readWorkspaceLimitsStore(isDefaultStorage ? USE_DEFAULT_STORAGE : resolvedStorage);
  const resolved = resolveWorkspaceLimitsForTarget(store, targetKey);
  const safety = resolved.safety;
  const probed = Boolean(safety?.probed || liveStatus?.connected);
  if (!probed) return "";
  if (Number.isFinite(resolved.hardware?.x) && Number.isFinite(resolved.hardware?.y)) {
    return "";
  }
  const softLimits = typeof liveStatus?.softLimitsEnabled === "boolean" || liveStatus?.softLimitsEnabled === null
    ? liveStatus.softLimitsEnabled
    : (safety?.soft_limits_enabled ?? null);
  if (softLimits === true) return "";
  if (softLimits === false) {
    return "固件未报告行程且软限位未开启，越界不会被拦截";
  }
  return "固件未报告行程且软限位状态未知，越界可能不会被拦截";
}

/** 生成界面显示的行程来源短文案（如“固件 300×200”、“手填 400×300”、“默认 100”）。 */
export function formatWorkspaceLimitsLabel(resolved) {
  const x = Number(resolved?.x_travel_mm) || DEFAULT_XY_TRAVEL_MM;
  const y = Number(resolved?.y_travel_mm) || DEFAULT_XY_TRAVEL_MM;
  const sx = resolved?.sources?.x || "default";
  const sy = resolved?.sources?.y || "default";
  const nameOf = (src) => (src === "manual" ? "手填" : src === "hardware" ? "固件" : "默认");
  if (sx === sy) {
    if (sx === "default" && x === DEFAULT_XY_TRAVEL_MM && y === DEFAULT_XY_TRAVEL_MM) {
      return `默认 ${DEFAULT_XY_TRAVEL_MM}`;
    }
    return `${nameOf(sx)} ${x}×${y}`;
  }
  return `X ${nameOf(sx)} ${x} · Y ${nameOf(sy)} ${y}`;
}

/** 当用户手填值大于该连接目标固件上报的行程时，返回安全提示文案；否则返回空串。 */
export function workspaceLimitsExceedsHardwareWarning(resolved) {
  const hwX = resolved?.hardware?.x;
  const hwY = resolved?.hardware?.y;
  const exceedsX = resolved?.sources?.x === "manual" && Number.isFinite(hwX) && resolved.x_travel_mm > hwX;
  const exceedsY = resolved?.sources?.y === "manual" && Number.isFinite(hwY) && resolved.y_travel_mm > hwY;
  if (!exceedsX && !exceedsY) return "";
  if (Number.isFinite(hwX) && Number.isFinite(hwY)) {
    return `大于固件报告的 ${hwX}×${hwY} mm，发送时仍按固件行程拦截`;
  }
  if (Number.isFinite(hwX)) {
    return `大于固件报告的 X ${hwX} mm，发送时仍按固件行程拦截`;
  }
  return `大于固件报告的 Y ${hwY} mm，发送时仍按固件行程拦截`;
}

/**
 * 归一化后端 `/api/connection/check` 返回的气泵三态能力（r95 / S2）：
 * - `{ state: "present", command: "M8" | "M7" }`
 * - `{ state: "absent", command: null }`
 * - `{ state: "unknown", command: null }`
 */
export function normalizeAirAssistCapability(raw) {
  const state = typeof raw?.state === "string" ? raw.state.trim().toLowerCase() : "";
  if (state === "present") {
    const command = typeof raw?.command === "string" ? raw.command.trim().toUpperCase() : "";
    if (command === "M7" || command === "M8") {
      return { state: "present", command };
    }
  }
  if (state === "absent") {
    return { state: "absent", command: null };
  }
  return { state: "unknown", command: null };
}

function normalizeStoredFeatures(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const out = {};
  if (Array.isArray(raw.axes)) {
    out.axes = raw.axes.map((a) => String(a || "").trim().toLowerCase()).filter(Boolean);
  }
  if (typeof raw.has_air_assist === "boolean") out.has_air_assist = raw.has_air_assist;
  if (raw.air_assist && typeof raw.air_assist === "object") {
    out.air_assist = normalizeAirAssistCapability(raw.air_assist);
  }
  if (typeof raw.has_door === "boolean") out.has_door = raw.has_door;
  if (typeof raw.has_estop_or_fault_pin === "boolean") out.has_estop_or_fault_pin = raw.has_estop_or_fault_pin;
  if (typeof raw.speed_map === "string" && raw.speed_map.trim()) out.speed_map = raw.speed_map.trim();
  return Object.keys(out).length ? out : null;
}

/**
 * 读取当前连接目标已知的固件气泵三态能力：
 * 只有当 `liveStatus` 已连接、通道与 `form` 一致且带有明确实时气泵数据时才优先取实时值；
 * 刷新页面恢复连接状态或跨通道查看时，回退读取 `form` 自身在 `moss.machineFeatures.v1` 中的握手缓存，
 * 都没有则为 `unknown`（绝不猜测、绝不串用另一通道）。
 */
export function resolveAirAssistCapability(form, liveStatus = null, storage = undefined) {
  if (liveStatus?.connected && !connectedTargetMismatch(liveStatus, form)) {
    const rawLive =
      liveStatus.airAssist
      ?? liveStatus.capabilities?.air_assist
      ?? liveStatus.features?.air_assist;
    if (rawLive && typeof rawLive === "object") {
      return normalizeAirAssistCapability(rawLive);
    }
  }
  const resolvedStorage = storage === undefined ? defaultStorage() : storage;
  const cached = resolveMachineFeaturesForTarget(resolvedStorage, form);
  if (cached?.air_assist) {
    return normalizeAirAssistCapability(cached.air_assist);
  }
  return { state: "unknown", command: null };
}

export function readMachineFeaturesStore(storage = defaultStorage()) {
  try {
    const raw = storage?.getItem?.(MACHINE_FEATURES_KEY);
    if (!raw) return { targets: {} };
    const parsed = JSON.parse(raw);
    if (!parsed?.targets || typeof parsed.targets !== "object" || Array.isArray(parsed.targets)) {
      return { targets: {} };
    }
    const normalized = {};
    for (const [k, entry] of Object.entries(parsed.targets)) {
      const key = String(k || "").trim();
      const features = normalizeStoredFeatures(entry?.features ?? entry);
      if (key && features) {
        normalized[key] = {
          features,
          updated_at: Number.isFinite(Number(entry?.updated_at)) ? Number(entry.updated_at) : 0,
        };
      }
    }
    return { targets: pruneTargetMap(normalized) };
  } catch (_error) {
    return { targets: {} };
  }
}

export function resolveMachineFeaturesForTarget(storeOrStorage, target) {
  const key = connectionTargetKey(target);
  if (!key) return null;
  const store = isStorageLike(storeOrStorage)
    ? readMachineFeaturesStore(storeOrStorage)
    : storeOrStorage?.targets && typeof storeOrStorage.targets === "object"
      ? storeOrStorage
      : { targets: {} };
  return store.targets[key]?.features || null;
}

export function syncHardwareMachineFeatures(features, targetOrStorage = undefined, maybeStorage = undefined) {
  const { resolvedStorage, targetKey } = resolveTargetAndStorage(targetOrStorage, maybeStorage);
  if (!targetKey) return null;
  const store = readMachineFeaturesStore(resolvedStorage);
  const nextTargets = { ...store.targets };
  const clean = normalizeStoredFeatures(features);
  if (clean) {
    nextTargets[targetKey] = {
      features: clean,
      updated_at: nextUpdatedAt(store.targets),
    };
  } else {
    delete nextTargets[targetKey];
  }
  const saved = { targets: pruneTargetMap(nextTargets) };
  try {
    resolvedStorage?.setItem?.(MACHINE_FEATURES_KEY, JSON.stringify(saved));
  } catch (_error) {
    // ignore
  }
  try {
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(new CustomEvent(MACHINE_FEATURES_EVENT, { detail: saved }));
    }
  } catch (_error) {
    // ignore
  }
  return clean;
}

/**
 * 消费 `/api/system/info` 透出的 `verified_connection_capabilities`（C1-2）：
 * 增量合并该目标的气泵三态到 `moss.machineFeatures.v1`（保留既有 `axes` / `speed_map` 等特征），
 * 并按固件行程刷新 `moss.workspaceLimits.v1`，供浏览器刷新与忙碌补握手完成后即时恢复真实能力。
 */
export function syncVerifiedCapabilitiesFromSystemInfo(verifiedCaps, storage = defaultStorage()) {
  const empty = { targetKey: "", airAssist: null, machineLimits: null, updated: false };
  if (!verifiedCaps || typeof verifiedCaps !== "object") return empty;
  const targetKey = connectionTargetKey(verifiedCaps.target_key);
  if (!targetKey) return empty;
  let updated = false;
  let airAssist = null;
  if (verifiedCaps.air_assist && typeof verifiedCaps.air_assist === "object") {
    airAssist = normalizeAirAssistCapability(verifiedCaps.air_assist);
    const existing = resolveMachineFeaturesForTarget(storage, targetKey) || {};
    const prevAir = existing.air_assist ? normalizeAirAssistCapability(existing.air_assist) : null;
    if (!prevAir || prevAir.state !== airAssist.state || prevAir.command !== airAssist.command) {
      syncHardwareMachineFeatures(
        {
          ...existing,
          air_assist: airAssist,
          has_air_assist: airAssist.state === "present",
        },
        targetKey,
        storage,
      );
      updated = true;
    }
  }
  let machineLimits = null;
  if (verifiedCaps.machine_limits && typeof verifiedCaps.machine_limits === "object") {
    machineLimits = verifiedCaps.machine_limits;
    syncHardwareWorkspaceLimits(machineLimits, targetKey, storage);
    updated = true;
  }
  return { targetKey, airAssist, machineLimits, updated };
}

function defaultStorage() {
  try {
    return globalThis.localStorage ?? null;
  } catch (_error) {
    return null;
  }
}

function normalizeFormObject(raw = {}) {
  return {
    connection_mode: raw.connection_mode === "serial" ? "serial" : "network",
    network_host: String(raw.network_host ?? ""),
    network_telnet_port: String(raw.network_telnet_port || DEFAULT_TELNET_PORT),
    port: String(raw.port ?? ""),
    baudrate: String(raw.baudrate || DEFAULT_BAUDRATE),
  };
}

function hasConfiguredTarget(raw) {
  if (!raw || typeof raw !== "object") return false;
  const mode = raw.connection_mode === "serial" ? "serial" : "network";
  return mode === "serial"
    ? Boolean(raw.port && String(raw.port).trim())
    : Boolean(raw.network_host && String(raw.network_host).trim());
}

function readKey(storage, key) {
  try {
    return storage?.getItem?.(key) ?? null;
  } catch (_error) {
    return null;
  }
}

/** 原样读出一组键（没存过为 null），供需要区分“没填”与“填了默认值”的调用方使用。 */
export function readRawConnection(keys, storage = defaultStorage()) {
  return Object.fromEntries(Object.entries(keys).map(([field, key]) => [field, readKey(storage, key)]));
}

/** 读一组键为连接表单（字符串）：模式只认 serial / network，端口与波特率空时给默认值。 */
export function readConnectionForm(keys, storage = defaultStorage()) {
  const raw = readRawConnection(keys, storage);
  return {
    connection_mode: raw.connection_mode === "serial" ? "serial" : "network",
    network_host: raw.network_host || "",
    network_telnet_port: raw.network_telnet_port || DEFAULT_TELNET_PORT,
    port: raw.port || "",
    baudrate: raw.baudrate || DEFAULT_BAUDRATE,
  };
}

/** 工作台保存的连接表单。 */
export function readWorkbenchConnection(storage = defaultStorage()) {
  return readConnectionForm(WORKBENCH_CONNECTION_KEYS, storage);
}

/** 写回工作台连接表单里给出的字段（值转字符串，null / undefined 存空串）；写不进去时静默跳过。 */
export function writeWorkbenchConnection(partial, storage = defaultStorage()) {
  for (const [field, value] of Object.entries(partial ?? {})) {
    const key = WORKBENCH_CONNECTION_KEYS[field];
    if (!key) continue;
    try {
      storage?.setItem?.(key, String(value ?? ""));
    } catch (_error) {
      // 存储受限时仅在当前会话生效
    }
  }
}

/**
 * 全局统一读取连接设置（2026-11-23 r58）：
 * 先按已填有效目标（host / port）优先选 `laser-forge-*`，未填时回退历史画板键 `laserLab.*`；
 * 默认浏览器存储被禁用或抛错时自动回退当次会话内存副本，保证全站页面与 AI 预览始终一致。
 */
export function readUnifiedConnection(storage = USE_DEFAULT_STORAGE) {
  const isDefault = storage === USE_DEFAULT_STORAGE;
  const resolved = isDefault ? defaultStorage() : storage;
  const wbRaw = readRawConnection(WORKBENCH_CONNECTION_KEYS, resolved);
  const drawRaw = readRawConnection(DRAW_CONNECTION_KEYS, resolved);
  if (hasConfiguredTarget(wbRaw)) {
    return readConnectionForm(WORKBENCH_CONNECTION_KEYS, resolved);
  }
  if (hasConfiguredTarget(drawRaw)) {
    return readConnectionForm(DRAW_CONNECTION_KEYS, resolved);
  }
  if (wbRaw.connection_mode) {
    return readConnectionForm(WORKBENCH_CONNECTION_KEYS, resolved);
  }
  if (drawRaw.connection_mode) {
    return readConnectionForm(DRAW_CONNECTION_KEYS, resolved);
  }
  if (isDefault && sessionFallbackForm) {
    return { ...sessionFallbackForm };
  }
  return readConnectionForm(WORKBENCH_CONNECTION_KEYS, resolved);
}

/**
 * 全局统一写入连接设置：只写入单一存储源 `laser-forge-*`，清理旧 `laserLab.*` 副本，并在默认存储下同步会话内存兜底。
 */
export function writeUnifiedConnection(partial, storage = USE_DEFAULT_STORAGE) {
  const isDefault = storage === USE_DEFAULT_STORAGE;
  const resolved = isDefault ? defaultStorage() : storage;
  const base = isDefault && sessionFallbackForm
    ? sessionFallbackForm
    : readUnifiedConnection(resolved);
  const merged = normalizeFormObject({ ...base, ...(partial ?? {}) });
  if (isDefault) {
    sessionFallbackForm = merged;
  }
  writeWorkbenchConnection(merged, resolved);
  for (const key of Object.values(DRAW_CONNECTION_KEYS)) {
    try {
      resolved?.removeItem?.(key);
    } catch (_error) {
      // 存储受限时跳过清理
    }
  }
}

/** 构造 `/api/connection/check` 握手请求载荷。 */
export function buildConnectionCheckPayload(form) {
  const mode = form?.connection_mode === "serial" ? "serial" : "network";
  if (mode === "serial") {
    return {
      connection_mode: "serial",
      port: String(form?.port ?? "").trim(),
      baudrate: Number(form?.baudrate) || Number(DEFAULT_BAUDRATE),
    };
  }
  return {
    connection_mode: "network",
    network_host: String(form?.network_host ?? "").trim(),
    network_telnet_port: Number(form?.network_telnet_port) || Number(DEFAULT_TELNET_PORT),
  };
}

/**
 * 统一执行一次硬件只读握手探测（`/api/connection/check`），供启动静默握手、统一连接弹窗与工作台开刻门禁共用。
 */
export async function probeControllerConnection(postJsonFn, form, now) {
  const mode = form?.connection_mode === "serial" ? "serial" : "network";
  const payload = buildConnectionCheckPayload(form);
  try {
    const res = await postJsonFn("/api/connection/check", payload);
    const checkedAt = now ?? Date.now();
    if (res?.ok && res?.data?.success) {
      const result = res.data.result || {};
      const connected = mode === "serial" ? Boolean(result.serial_connected) : Boolean(result.network_connected);
      const summary = result.summary || (connected ? "控制器已连接 ($32=1 就绪)" : "未检测到控制器连接");
      const identity = normalizeDeviceIdentity(result.identity);
      const softLimitsEnabled = typeof result.soft_limits_enabled === "boolean" ? result.soft_limits_enabled : null;
      const homingEnabled = typeof result.homing_enabled === "boolean" ? result.homing_enabled : null;
      const backendMachineSwapped = Boolean(result.machine_swapped);
      const profileClearedByBackend = Boolean(result.profile_cleared);
      const backendSwapNotice = typeof result.machine_swap_notice === "string" ? result.machine_swap_notice.trim() : "";
      const machineProfiles = result.machine_profiles && typeof result.machine_profiles === "object"
        ? result.machine_profiles
        : null;
      const handshakeMeta = {
        probed: connected,
        identity,
        softLimitsEnabled,
        homingEnabled,
        machineSwapped: backendMachineSwapped,
        machineSwapNotice: backendSwapNotice,
      };
      const rawLimits = result.machine_limits || null;
      if (connected && rawLimits && typeof rawLimits === "object") {
        Object.defineProperty(rawLimits, HANDSHAKE_META_SYMBOL, {
          value: handshakeMeta,
          enumerable: false,
          configurable: true,
        });
      }
      const targetKey = connectionTargetKey(form);
      let swapPreviewNotice = "";
      if (connected && backendMachineSwapped) {
        swapPreviewNotice = backendSwapNotice || "检测到同地址换了机器，已清旧档案";
      } else if (connected && identity) {
        const prevIdentity = readWorkspaceLimitsStore()?.targets?.[targetKey]?.identity;
        if (prevIdentity && !isSameDeviceIdentity(prevIdentity, identity)) {
          const addr = formatTargetAddressFromKey(targetKey);
          swapPreviewNotice = `检测到 ${addr} 上的机器已更换（原 ${formatDeviceIdentity(prevIdentity)} → 新 ${formatDeviceIdentity(identity)}），已重置行程与运动参数`;
        }
      }
      const airAssist = normalizeAirAssistCapability(
        result.capabilities?.air_assist ?? result.features?.air_assist,
      );
      const featuresWithAir = result.features && typeof result.features === "object"
        ? { ...result.features, air_assist: airAssist }
        : null;
      const deferredHandshake = Boolean(result.deferred_handshake);
      const liveStatus = normalizeLiveMachineStatus(result.live_status);
      const errorCode = typeof result.error_code === "string" ? result.error_code : "";
      const machine = result.machine && typeof result.machine === "object" && typeof result.machine.id === "string"
        ? {
            id: result.machine.id,
            display_name: String(result.machine.display_name || ""),
            kind: String(result.machine.kind || mode),
          }
        : null;
      const baseConnectText = connected
        ? deferredHandshake
          ? `已接入：${summary}`
          : `已连接（硬件握手通过）：${summary}；语音和 AI 发送时没指定串口或 IP 就用这个连接`
        : summary;
      const finalText = swapPreviewNotice ? `${baseConnectText}；${swapPreviewNotice}` : baseConnectText;
      return {
        connected,
        deferredHandshake,
        errorCode,
        status: {
          connected,
          ownedBySession: connected,
          mode,
          targetKey,
          summary: result.summary,
          checkedAt,
          isFluidnc: Boolean(result.features),
          features: featuresWithAir,
          capabilities: result.capabilities || null,
          airAssist,
          identity,
          machine,
          softLimitsEnabled,
          homingEnabled,
          deferredHandshake,
          liveStatus,
          errorCode,
        },
        bannerTone: connected ? (swapPreviewNotice ? "warn" : "ok") : "bad",
        logLevel: connected ? (swapPreviewNotice ? "warn" : "ok") : "warn",
        text: finalText,
        machineLimits: rawLimits,
        identity,
        softLimitsEnabled,
        homingEnabled,
        handshakeMeta,
        identityChangedNotice: swapPreviewNotice,
        machineSwapped: backendMachineSwapped || Boolean(swapPreviewNotice),
        profileClearedByBackend,
        machineProfiles,
      };
    }
    const errMsg = res?.data?.result || "探测失败：未检测到控制器连接";
    return {
      connected: false,
      status: { connected: false, summary: errMsg, checkedAt, isFluidnc: false, features: null },
      bannerTone: "bad",
      logLevel: "error",
      text: errMsg,
      machineLimits: null,
    };
  } catch (error) {
    const checkedAt = now ?? Date.now();
    const message = error instanceof Error ? error.message : String(error);
    return {
      connected: false,
      status: { connected: false, summary: "连接探测网络异常", checkedAt, isFluidnc: false, features: null },
      bannerTone: "bad",
      logLevel: "error",
      text: `连接探测网络异常：${message}`,
      machineLimits: null,
    };
  }
}

/**
 * 当前连接的后端宿主是否支持 USB 串口：
 * 串口能力属于后端宿主——仅当运行在 Tauri Android App 内且未开启“连接电脑 MOSS”时隐藏串口；
 * 电脑桌面端、电脑浏览器，以及安卓手机浏览器通过 `http://<device-ip>:<port>` 访问电脑端时均保留串口。
 */
export function isHostSerialAvailable({
  win = globalThis.window,
  nav = globalThis.navigator,
  remote = isRemoteMode(),
} = {}) {
  if (remote) return true;
  const inLocalAndroidApp = isTauriHost(win) && detectClientOs(nav) === "android";
  return !inLocalAndroidApp;
}

/**
 * 本地连接表单目标变化时是否应向后端发送 `/api/connection/disconnect`：
 * 只在非只读客户端（非手机远程连接模式、非局域网浏览器）且当前为桌面主窗口（`hasDesktopSession()`）
 * 或该会话确实是当前连接的所有者时才发断开请求，防止手机 / 局域网改本地表单清掉桌面的已连接状态。
 */
export function shouldAutoDisconnectOnFormChange({
  wasConnected = false,
  desktopMain = hasDesktopSession(),
  readOnlyClient = isReadOnlyReferenceClient(),
  sessionOwnedConnection = false,
} = {}) {
  if (!wasConnected || readOnlyClient) return false;
  return Boolean(desktopMain || sessionOwnedConnection);
}

/** 连接表单按通道拆分的目标键，格式与后端 `target_key` 一致（空串口为 `serial::<波特率>`）。 */
export function channelTargetKeys({ mode, serialPort, baudrate, networkHost, telnetPort }) {
  return {
    mode,
    serialKey: `serial:${normalizeSerialPort(serialPort)}:${baudrate}`,
    networkKey: `network:${formatNetworkTargetHost(networkHost)}:${telnetPort}`,
  };
}

/**
 * 表单变化是否改到了“当前已连接通道自己的”主机 / 串口 / 波特率。
 * 双通道界面里点另一张通道卡只改 `mode`（查看动作），在另一通道上编辑地址也不影响已连接通道，
 * 这两类都不应清掉连接状态或向后端发断开。已连接通道取后端 `targetKey` 的前缀，缺失时按变化前的模式。
 */
export function connectedChannelTargetChanged({ prev, next, statusTargetKey = "" }) {
  if (!prev || !next) return true;
  const key = String(statusTargetKey || "").trim().toLowerCase();
  const channel = key.startsWith("serial:")
    ? "serial"
    : key.startsWith("network:")
      ? "network"
      : prev.mode === "serial" ? "serial" : "network";
  return channel === "serial"
    ? prev.serialKey !== next.serialKey && !backendTargetMatchesLocal(prev.serialKey, next.serialKey)
    : prev.networkKey !== next.networkKey && !backendTargetMatchesLocal(prev.networkKey, next.networkKey);
}

/**
 * 已连接、但连着的不是表单当前所选目标时，返回实际已连接的后端 `targetKey`；否则返回空串。
 * 双通道界面里点另一张通道卡只改查看对象（`connectedChannelTargetChanged`），后端仍连着原通道：
 * 界面要如实显示原通道，开刻 / 续雕也不能把“已连接”当成所选新通道已握手。状态缺 `targetKey` 时按同一目标处理。
 */
export function connectedTargetMismatch(status, form) {
  if (status?.connected !== true) return "";
  const statusKey = String(status.targetKey || "").trim();
  if (!statusKey) return "";
  const formKey = connectionTargetKey(form);
  return formKey && backendTargetMatchesLocal(statusKey, formKey) ? "" : statusKey;
}

/** 后端 `targetKey` → 连接摘要里的通道名与地址（串口 `COM3 · 115200`，网络 `主机:端口`）。 */
export function describeConnectedTargetKey(targetKey) {
  const key = String(targetKey || "").trim();
  if (key.startsWith("serial:")) {
    const rest = key.slice("serial:".length);
    const colonIdx = rest.lastIndexOf(":");
    const port = colonIdx > 0 ? rest.slice(0, colonIdx) : rest;
    const baud = colonIdx > 0 ? rest.slice(colonIdx + 1) : "";
    return { modeLabel: "串口", targetText: baud ? `${port} · ${baud}` : port };
  }
  return { modeLabel: "网络", targetText: formatTargetAddressFromKey(key) };
}

/** 主动断开当前激光机连接（同步清除后端本进程连通态；存在运行中或待确认任务时返回 busy）。 */
export async function disconnectControllerConnection(postJsonFn) {
  try {
    const res = await postJsonFn("/api/connection/disconnect", {});
    if (res?.ok && res?.data?.success) {
      return {
        ok: true,
        busy: false,
        status: { connected: false, summary: "未连接" },
        text: "已断开激光雕刻机连接",
      };
    }
    const errCode = res?.data?.detail?.error_code || "";
    const msg = res?.data?.result || res?.error || "断开连接失败";
    return {
      ok: false,
      busy: res?.status === 409 || errCode === "device_busy",
      message: msg,
    };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return {
      ok: false,
      busy: false,
      message: `断开连接网络异常：${message}`,
    };
  }
}

/** 空闲期轻量巡检当前已连接设备是否仍然在线（串口零打开查拔线，网络短超时只读查状态）。 */
export async function checkControllerPresence(postJsonFn) {
  try {
    const res = await postJsonFn("/api/connection/presence", {});
    if (res?.ok && res?.data?.success) {
      const r = res.data.result || {};
      return {
        ok: true,
        connected: r.connected === null ? null : Boolean(r.connected),
        lost: Boolean(r.lost),
        busy: Boolean(r.busy),
        targetKey: r.target_key || "",
        summary: r.summary || "",
      };
    }
    return { ok: false, connected: true, lost: false, busy: false, summary: "" };
  } catch {
    return { ok: false, connected: true, lost: false, busy: false, summary: "" };
  }
}

/**
 * 设备连接面板的双通道并列视图：
 * - 同时展示已保存的 USB 串口与 Wi-Fi 网络参数，切换查看时不隐藏另一路已存配置；
 * - 同一时刻仅单活连接一条链路，同连一台机器时优先推荐 USB 串口。
 */
export function dualChannelCardsView(form, status, { serialAvailable = true } = {}) {
  const effectiveMode = serialAvailable && form?.connection_mode === "serial" ? "serial" : "network";
  const port = String(form?.port ?? "").trim();
  const baud = Number(form?.baudrate) || Number(DEFAULT_BAUDRATE);
  const host = String(form?.network_host ?? "").trim();
  const telnetPort = Number(form?.network_telnet_port) || Number(DEFAULT_TELNET_PORT);
  const serialKey = port ? `serial:${normalizeSerialPort(port)}:${baud}` : "";
  const networkKey = host ? `network:${formatNetworkTargetHost(host)}:${telnetPort}` : "";
  const isConnected = Boolean(status?.connected);
  const statusTargetKey = String(status?.targetKey || "").trim();
  const serialConnected = isConnected && (
    statusTargetKey
      ? Boolean(serialKey) && backendTargetMatchesLocal(statusTargetKey, serialKey)
      : status?.mode === "serial" || (!status?.mode && effectiveMode === "serial")
  );
  const networkConnected = isConnected && (
    statusTargetKey
      ? Boolean(networkKey) && backendTargetMatchesLocal(statusTargetKey, networkKey)
      : status?.mode === "network" || (!status?.mode && effectiveMode === "network")
  );
  const cards = [];
  if (serialAvailable) {
    cards.push({
      mode: "serial",
      title: "USB 串口",
      badge: "优先推荐",
      targetReady: Boolean(port),
      targetText: port ? `${port} · ${baud}` : "未选串口",
      selected: effectiveMode === "serial",
      connected: serialConnected,
    });
  }
  cards.push({
    mode: "network",
    title: "Wi-Fi 网络",
    badge: "免插线",
    targetReady: Boolean(host),
    targetText: host ? `${host}:${telnetPort}` : "未填 IP",
    selected: effectiveMode === "network",
    connected: networkConnected,
  });
  return cards;
}

/**
 * 比对后端上报的连接目标键（`serial:<port>:<baud>` / `network:<host>:<port>`）与本地表单目标键是否指向同一目标：
 * - 统一剥离 Windows `\\.\` 前缀并将 `comN` 规范为大写 `COMN`；
 * - 统一剥离 IPv6 首尾方括号并将网络主机名转小写；
 * - `allowEmptyLocalTarget=true`（掉线告警归属）时，允许前端未手选串口 `serial::<baud>` 匹配后端自动选取的同波特率枚举串口。
 */
export function backendTargetMatchesLocal(
  backendTargetKey,
  localTargetKey,
  { allowEmptyLocalTarget = false } = {},
) {
  const bRaw = String(backendTargetKey ?? "").trim();
  const lRaw = String(localTargetKey ?? "").trim();
  if (!bRaw || !lRaw) return allowEmptyLocalTarget;
  const parseKey = (raw) => {
    const firstColon = raw.indexOf(":");
    if (firstColon <= 0) return null;
    const mode = raw.slice(0, firstColon).toLowerCase();
    if (mode === "serial") {
      const lastColon = raw.lastIndexOf(":");
      if (lastColon <= firstColon) return null;
      const addr = raw.slice(firstColon + 1, lastColon).trim();
      const num = Number(raw.slice(lastColon + 1).trim());
      if (!Number.isFinite(num) || num <= 0) return null;
      return { mode, addr: normalizeSerialPort(addr), num };
    }
    if (mode === "network") {
      const parsed = parseNetworkTargetRest(raw.slice(firstColon + 1));
      if (!parsed) return null;
      return { mode, addr: parsed.host, num: parsed.port };
    }
    return null;
  };
  const b = parseKey(bRaw);
  const l = parseKey(lRaw);
  if (!b || !l || b.mode !== l.mode || b.num !== l.num) return false;
  if (!l.addr) return allowEmptyLocalTarget;
  return b.addr === l.addr;
}

/** 工作台连接卡、画板连接卡与画板底部操作条共用的紧凑连接摘要视图。 */
export function connectionSummaryView(form, status) {
  const serial = form?.connection_mode === "serial";
  const modeLabel = serial ? "串口" : "网络";
  const host = String(form?.network_host ?? "").trim();
  const port = String(form?.port ?? "").trim();
  const telnetPort = Number(form?.network_telnet_port) || Number(DEFAULT_TELNET_PORT);
  const baud = Number(form?.baudrate) || Number(DEFAULT_BAUDRATE);
  const targetReady = serial ? Boolean(port) : Boolean(host);
  const targetText = serial
    ? (targetReady ? `${port} · ${baud}` : "未选串口")
    : (targetReady ? `${host}:${telnetPort}` : "未填 IP");
  if (status?.connected === null) {
    return { modeLabel, targetReady, targetText, statusText: "状态未知", statusTone: "warn" };
  }
  if (!status?.checkedAt) {
    return { modeLabel, targetReady, targetText, statusText: "未连接", statusTone: "off" };
  }
  if (status.connected) {
    // 已连接的是另一通道（只点了另一张通道卡）：摘要仍显示接下来操作要用的所选通道，状态如实写“未连接”
    // 并注明实际连着哪条，不能把所选通道显示成“已连接”，也不能让人以为操作会发往已连接的那条
    const elsewhereKey = connectedTargetMismatch(status, form);
    if (elsewhereKey) {
      const elsewhere = describeConnectedTargetKey(elsewhereKey);
      return {
        modeLabel,
        targetReady,
        targetText,
        statusText: `未连接（当前连着${elsewhere.modeLabel} ${elsewhere.targetText}）`,
        statusTone: "warn",
      };
    }
    const live = status.liveStatus;
    if (live?.non_idle) {
      const tone = live.state === "Alarm" ? "bad" : live.busy ? "ok" : "warn";
      return {
        modeLabel,
        targetReady,
        targetText,
        statusText: live.label_zh || "运行中",
        statusTone: tone,
      };
    }
    return { modeLabel, targetReady, targetText, statusText: "已连接", statusTone: "ok" };
  }
  return {
    modeLabel,
    targetReady,
    targetText,
    statusText: status.summary || "未连接",
    statusTone: "bad",
  };
}
