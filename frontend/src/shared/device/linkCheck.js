/**
 * 机器体检 · 测通信速度（融合技术书 r108）：连发 `G4 P0`（不运动、不出光）测这台机器每秒能送多少行，
 * 后端按连接描述（网络 `主机:端口` / 串口 `端口@波特率`）记下，生成照片位图时据此提示会不会走走停停。
 */

import { normalizeNetworkHost, normalizeSerialPort } from "./deviceConnection.js";

/** 与后端 `ConnectionSpec::canonical_target_key` 相同格式的机器标识。 */
export function linkCheckTarget(form = {}) {
  if (form.connection_mode === "serial") {
    const port = normalizeSerialPort(form.port);
    const baud = Number(form.baudrate);
    return port && Number.isFinite(baud) && baud > 0 ? `${port}@${Math.round(baud)}` : "";
  }
  const host = normalizeNetworkHost(form.network_host);
  const port = Number(form.network_telnet_port);
  if (!host || !Number.isFinite(port) || port < 1) return "";
  return host.includes(":") ? `[${host}]:${Math.round(port)}` : `${host}:${Math.round(port)}`;
}

/** `POST /api/device/link-check` 的请求体（界面按钮即确认）。 */
export function linkCheckBody(form = {}) {
  return form.connection_mode === "serial"
    ? { confirmed: true, connection_mode: "serial", port: String(form.port ?? "").trim(), baudrate: Number(form.baudrate) }
    : {
        confirmed: true,
        connection_mode: "network",
        network_host: String(form.network_host ?? "").trim(),
        network_telnet_port: Number(form.network_telnet_port),
      };
}

/** 规范化机器标识用于比较：串口只对 Windows `\\.\` / `COMn` 规范化，macOS/Linux 路径保留大小写；网络主机小写。 */
function normalizeTargetCompare(raw) {
  const trimmed = String(raw ?? "").trim();
  if (!trimmed) return "";
  const atIdx = trimmed.lastIndexOf("@");
  if (atIdx > 0) {
    const port = normalizeSerialPort(trimmed.slice(0, atIdx));
    const baud = trimmed.slice(atIdx + 1).trim();
    return `${port}@${baud}`;
  }
  if (trimmed.startsWith("[")) {
    const closeIdx = trimmed.lastIndexOf("]");
    if (closeIdx > 0) {
      const host = normalizeNetworkHost(trimmed.slice(1, closeIdx));
      const tail = trimmed.slice(closeIdx + 1).trim();
      if (host && tail.startsWith(":")) {
        const port = tail.slice(1).trim();
        if (/^\d+$/.test(port)) {
          return host.includes(":") ? `[${host}]:${port}` : `${host}:${port}`;
        }
      }
      if (host && !tail) {
        return host.includes(":") ? `[${host}]` : host;
      }
    }
  }
  const firstColon = trimmed.indexOf(":");
  const lastColon = trimmed.lastIndexOf(":");
  if (firstColon > 0 && firstColon === lastColon) {
    const host = normalizeNetworkHost(trimmed.slice(0, firstColon));
    const port = trimmed.slice(firstColon + 1).trim();
    if (host && /^\d+$/.test(port)) {
      return `${host}:${port}`;
    }
  }
  return trimmed.toLowerCase();
}

/** 从 `GET /api/device/link-check` 的结果里找这台机器的记录。 */
export function findLinkCapacity(status, target) {
  if (!target || !Array.isArray(status?.targets)) return null;
  const exact = status.targets.find((entry) => entry?.target === target);
  if (exact) return exact;
  const norm = normalizeTargetCompare(target);
  return status.targets.find((entry) => normalizeTargetCompare(entry?.target) === norm) || null;
}

/** 从 `GET /api/machines` 的结果里按连接描述查找已登记的机器摘要。 */
export function findRegisteredMachine(machinesStatus, target) {
  if (!target || !Array.isArray(machinesStatus?.machines)) return null;
  const norm = normalizeTargetCompare(target);
  for (const machine of machinesStatus.machines) {
    const addresses = Array.isArray(machine?.addresses) ? machine.addresses : [];
    const hit = addresses.some((addr) => normalizeTargetCompare(addr?.target) === norm);
    if (hit) {
      const laserClass = typeof machine?.laser_class === "string" ? machine.laser_class.trim().toLowerCase() : "";
      const materials =
        machine?.materials && typeof machine.materials === "object" && !Array.isArray(machine.materials)
          ? machine.materials
          : null;
      return {
        id: String(machine?.id ?? ""),
        display_name: String(machine?.display_name ?? "").trim(),
        ...(laserClass ? { laser_class: laserClass } : {}),
        ...(materials ? { materials } : {}),
      };
    }
  }
  return null;
}

/** 机器体检卡标题旁显示的机器名：优先已登记机器名，没有就回退连接描述。 */
export function linkMachineName(entry, fallbackTarget = "", machineHint = null) {
  const fromEntry = typeof entry?.machine?.display_name === "string" ? entry.machine.display_name.trim() : "";
  if (fromEntry) return fromEntry;
  const fromHint = typeof machineHint?.display_name === "string" ? machineHint.display_name.trim() : "";
  if (fromHint) return fromHint;
  return String(fallbackTarget ?? "").trim();
}

/** 把秒级时间戳格式化为本地 `月/日 时:分`；无效时返回空串。 */
export function formatLinkHistoryTime(measuredAtSec) {
  const sec = Number(measuredAtSec);
  if (!Number.isFinite(sec) || sec <= 0) return "";
  const date = new Date(sec * 1000);
  if (Number.isNaN(date.getTime())) return "";
  const pad2 = (n) => String(n).padStart(2, "0");
  return `${date.getMonth() + 1}/${date.getDate()} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

/**
 * 格式化机器体检历史为一行“最近 N 次：月/日 时:分 约 X 行/秒 · …”：
 * 最多显示最近 `maxItems`（默认 5）条，最新在前；没有有效历史时返回 null。
 */
export function linkHistoryText(entryOrHistory, { maxItems = 5 } = {}) {
  const raw = Array.isArray(entryOrHistory)
    ? entryOrHistory
    : Array.isArray(entryOrHistory?.history)
      ? entryOrHistory.history
      : [];
  const valid = raw
    .map((item) => {
      const lines = Number(item?.lines_per_sec);
      const timeText = formatLinkHistoryTime(item?.measured_at);
      if (!Number.isFinite(lines) || lines <= 0 || !timeText) return null;
      return `${timeText} 约 ${Math.round(lines)} 行/秒`;
    })
    .filter(Boolean);
  if (valid.length === 0) return null;
  const limit = Math.max(1, Math.floor(Number(maxItems) || 5));
  const recent = valid.slice(-limit).reverse();
  return `最近 ${recent.length} 次：${recent.join(" · ")}`;
}

/** 体检结果拆分：短数值供右侧显示，完整说明放标题下方（保留测速原始含义与建议上限）。 */
export function linkCapacityParts(entry) {
  const lines = Number(entry?.lines_per_sec);
  if (!Number.isFinite(lines) || lines <= 0) return null;
  const roundedLines = Math.round(lines);
  return {
    shortValue: `${roundedLines} 行/秒`,
    detailText: linkCapacityText(entry),
  };
}

/** 体检结果的一行说明；没有记录时返回 null。 */
export function linkCapacityText(entry) {
  const lines = Number(entry?.lines_per_sec);
  if (!Number.isFinite(lines) || lines <= 0) return null;
  const parts = [`每秒约能送 ${Math.round(lines)} 行`];
  const hint = Number(entry?.photo_feed_hint_mm_per_min);
  if (Number.isFinite(hint) && hint > 0) parts.push(`照片（0.1 mm 行距）建议不超过 ${Math.round(hint)} mm/min`);
  const serialLimit = Number(entry?.serial_lines_limit);
  const measured = Number(entry?.measured_lines_per_sec);
  if (Number.isFinite(serialLimit) && Number.isFinite(measured) && measured > serialLimit) {
    parts.push("受串口波特率限制");
  }
  return parts.join(" · ");
}
