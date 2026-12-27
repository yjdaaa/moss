import { connectionTargetKey, readUnifiedConnection } from "../device/deviceConnection.js";

/**
 * 急停请求的时限：后端各台最多等 4 秒，按启动地址去连时最多 10 秒，前端要等得比它久才拿得到逐台结果。
 * 超时只代表前端不再等，绝不当作“已停机”。
 */
export const ESTOP_SEND_TIMEOUT_MS = 12000;

/**
 * 页面表单 → `/api/safe-action` 的显式设备目标；目标没填时返回 null（绝不猜设备）。
 * 表单字段与发送请求一致：`connection_mode`、`port`、`baudrate`、`network_host`、`network_telnet_port`。
 */
export function estopTargetArgs(form) {
  if (!form) return null;
  if (form.connection_mode === "serial") {
    const port = String(form.port || "").trim();
    return port ? { connection_mode: "serial", port, baudrate: Number(form.baudrate) || 115200 } : null;
  }
  const host = String(form.network_host || "").trim();
  return host ? { connection_mode: "network", host, telnet_port: Number(form.network_telnet_port) || 23 } : null;
}

function estopAddressKey(target) {
  if (target?.connection_mode === "serial") {
    const port = /^com\d+$/i.test(target.port) ? target.port.toLowerCase() : target.port;
    return `serial:${port}@${target.baudrate}`;
  }
  if (target?.connection_mode === "network") {
    const host = target.host.toLowerCase().replace(/^\[|\]$/g, "");
    return `tcp:${host}:${target.telnet_port}`;
  }
  return "";
}

/** 将急停目标对象或后端 target 描述规范化为跨弹窗去重/顶替用的设备键；无法识别时返回空串。 */
export function estopTargetKey(target) {
  if (!target) return "";
  if (typeof target === "string") {
    const parsed = estopTargetFromDescription(target);
    return parsed ? estopAddressKey(parsed) : target.trim().toLowerCase();
  }
  return estopAddressKey(target);
}

/** 将急停目标对象或后端 target 描述格式化为面向用户的清晰设备地址（供失败提示指明哪台没停住）。 */
export function formatEstopTargetLabel(target) {
  if (!target) return "";
  if (typeof target === "string") {
    const parsed = estopTargetFromDescription(target);
    if (parsed) return formatEstopTargetLabel(parsed);
    return target.trim();
  }
  if (target.connection_mode === "serial") {
    const port = String(target.port || "").trim();
    if (!port) return "";
    return `${port}@${Number(target.baudrate) || 115200}`;
  }
  if (target.connection_mode === "network") {
    const host = String(target.host || "").trim();
    if (!host) return "";
    const formattedHost = host.includes(":") && !host.startsWith("[") ? `[${host}]` : host;
    return `${formattedHost}:${Number(target.telnet_port) || 23}`;
  }
  return "";
}

/** 活动作业或后端已连接 `target_key`（如 `serial:COM3:115200` / `network:127.0.0.1:23`）解析为设备地址参数。 */
export function estopTargetFromDescription(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (/^serial:/i.test(trimmed)) {
    const rest = trimmed.replace(/^serial:(?:\/\/)?/i, "").trim();
    // 空串口（如前端未选串口时的 `serial::115200`）不是有效目标，必须返回 null 才不会截断后续兜底
    if (!rest || /^[:@]/.test(rest)) return null;
    const match = rest.match(/^(.+)[:@](\d+)$/);
    if (match) {
      return estopTargetArgs({ connection_mode: "serial", port: match[1], baudrate: match[2] });
    }
    return estopTargetArgs({ connection_mode: "serial", port: rest, baudrate: 115200 });
  }
  const raw = trimmed.replace(/^(?:tcp:\/\/|network:)/i, "");
  const serial = raw.match(/^(.+)@(\d+)$/);
  if (serial) return estopTargetArgs({ connection_mode: "serial", port: serial[1], baudrate: serial[2] });
  const tcp = raw.match(/^(?:\[([^\]]+)\]|([^:\s/]+)):(\d+)$/);
  return tcp ? estopTargetArgs({ connection_mode: "network", network_host: tcp[1] || tcp[2], network_telnet_port: tcp[3] }) : null;
}

let startupKey = "";
let openedAt = { wall: 0, tick: 0 };

/** 记下这次打开时要自动连接的那台。 */
export function rememberStartupAddress(form = readUnifiedConnection()) {
  startupKey = estopTargetArgs(form) ? connectionTargetKey(form) : "";
  openedAt = { wall: Date.now(), tick: performance.now() };
}

/**
 * 随急停带给后端的候选地址：后端一台相关设备都没有时才会去连它。
 * 保存的地址这次打开后改过一次就作废，返回 null；连没连着由后端判断。
 * `opened_ms_ago` 让后端分清这一页是断开之前还是之后打开的：之后打开的又会自动连接，急停也要去连它。
 */
export function startupEstopCandidate(form = readUnifiedConnection()) {
  if (!startupKey) return null;
  if (connectionTargetKey(form) !== startupKey) {
    startupKey = "";
    return null;
  }
  // 电脑睡眠时 performance.now() 会停、系统时间可能被往回调，取大的那个，宁可算作早就打开
  const age = Math.max(Date.now() - openedAt.wall, performance.now() - openedAt.tick);
  return { ...estopTargetArgs(form), opened_ms_ago: Math.round(age) };
}
