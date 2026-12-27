import {
  DEFAULT_BAUDRATE,
  DEFAULT_TELNET_PORT,
  DEVICE_LOG_EVENT,
  DRAW_CONNECTION_KEYS,
  WORKBENCH_CONNECTION_KEYS,
  connectionTargetKey,
  defaultStorage,
} from "./deviceTargetKey.js";

let sessionFallbackForm = null;
const recentDeviceLogs = [];
const MAX_BUFFERED_DEVICE_LOGS = 50;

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
export function readUnifiedConnection(storage = undefined) {
  const isDefault = storage === undefined;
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
export function writeUnifiedConnection(partial, storage = undefined) {
  const isDefault = storage === undefined;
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

export function resolveStorageAndTarget(target, storage) {
  const isDefaultStorage = storage === undefined;
  const resolvedStorage = isDefaultStorage ? defaultStorage() : storage;
  const targetKey = target === undefined
    ? connectionTargetKey(readUnifiedConnection(storage))
    : connectionTargetKey(target);
  return { resolvedStorage, targetKey, isDefaultStorage };
}
