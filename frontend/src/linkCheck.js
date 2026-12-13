/**
 * 机器体检 · 测通信速度（融合技术书 r108）：连发 `G4 P0`（不运动、不出光）测这台机器每秒能送多少行，
 * 后端按连接描述（网络 `主机:端口` / 串口 `端口@波特率`）记下，生成照片位图时据此提示会不会走走停停。
 */

/** 与后端 `ConnectionSpec::describe` 相同格式的机器标识。 */
export function linkCheckTarget(form = {}) {
  if (form.connection_mode === "serial") {
    const port = String(form.port ?? "").trim();
    const baud = Number(form.baudrate);
    return port && Number.isFinite(baud) && baud > 0 ? `${port}@${Math.round(baud)}` : "";
  }
  const host = String(form.network_host ?? "").trim().replace(/^\[/, "").replace(/\]$/, "");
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

/** 从 `GET /api/device/link-check` 的结果里找这台机器的记录。 */
export function findLinkCapacity(status, target) {
  if (!target || !Array.isArray(status?.targets)) return null;
  return status.targets.find((entry) => entry?.target === target) || null;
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
