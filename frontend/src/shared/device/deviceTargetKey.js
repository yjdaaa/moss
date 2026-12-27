import { hasDesktopSession, isReadOnlyReferenceClient, isRemoteMode, isTauriHost } from "../api/authSession.js";
import { detectClientOs } from "../lib/platform.js";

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

export function isStorageLike(candidate) {
  return Boolean(
    candidate
    && typeof candidate === "object"
    && (typeof candidate.getItem === "function" || typeof candidate.setItem === "function"),
  );
}

export function defaultStorage() {
  try {
    return globalThis.localStorage ?? null;
  } catch (_error) {
    return null;
  }
}

export function pruneTargetMap(targets, maxCount = MAX_SAVED_TARGETS) {
  const entries = Object.entries(targets || {}).filter(([k]) => Boolean(String(k || "").trim()));
  if (entries.length <= maxCount) {
    return Object.fromEntries(entries);
  }
  entries.sort((a, b) => (Number(a[1]?.updated_at) || 0) - (Number(b[1]?.updated_at) || 0));
  return Object.fromEntries(entries.slice(entries.length - maxCount));
}

export function nextUpdatedAt(targets) {
  let maxTs = Date.now();
  for (const entry of Object.values(targets || {})) {
    const ts = Number(entry?.updated_at) || 0;
    if (ts >= maxTs) maxTs = ts + 1;
  }
  return maxTs;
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

export function parseNetworkTargetRest(rest) {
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

export function normalizeDeviceIdentity(raw) {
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

export function formatTargetAddressFromKey(targetKey) {
  const key = String(targetKey || "").trim();
  if (key.startsWith("network:")) return key.slice("network:".length);
  if (key.startsWith("serial:")) {
    const rest = key.slice("serial:".length);
    const colonIdx = rest.lastIndexOf(":");
    return colonIdx > 0 ? rest.slice(0, colonIdx) : rest;
  }
  return key;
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
