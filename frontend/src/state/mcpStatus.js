/**
 * 顶栏“小智”胶囊状态（技术书 §9.5.3，验收 A-73）。
 *
 * 只根据后端真实字段判定，不做任何猜测：
 * - 未配置：没有接入点地址（mcp.configured=false）
 * - 未连接：已配置，但桥当前没有连上接入点（mcp.connected=false）
 * - 已连接：已连接；官方链路无法得知设备会话，连上即视为已连接
 *
 * 内置链路（NV5）：设备直接连 MOSS 的内置语音服务，与小智桥无关，只看内置服务上报的设备会话数——
 * null 为服务未运行（未连接），0 为等待设备，大于 0 为已连接。
 *
 * 2026-11-17 删除自建链路：除 `builtin` 外的取值都按官方链路判定。
 */

export const MCP_PILL_STATES = ["unconfigured", "disconnected", "waiting_device", "connected"];

const LABELS = {
  unconfigured: "未配置",
  disconnected: "未连接",
  waiting_device: "等待设备",
  connected: "已连接",
};

export function mcpPillState(mcp, voice) {
  const link = voice?.mode === "builtin" ? "内置" : "官方";
  let key;
  if (voice?.mode === "builtin") {
    const sessions = voice?.device_sessions;
    key = typeof sessions !== "number" ? "disconnected" : sessions > 0 ? "connected" : "waiting_device";
  } else if (!mcp?.configured) {
    key = "unconfigured";
  } else if (mcp.connected !== true) {
    key = "disconnected";
  } else {
    key = "connected";
  }
  const label = LABELS[key];
  return {
    key,
    link,
    label,
    text: key === "unconfigured" ? `小智 · ${label}` : `小智 · ${link} · ${label}`,
  };
}

/**
 * 顶栏状态条的语音胶囊列表（2026-12-12 r103）：
 * - 内置链路拆成「内置服务」与「小智」两颗独立胶囊，一眼区分本机服务运行与小智硬件连接；
 * - 官方链路无法得知小智硬件在线态，展示一颗「官方小智」云端桥胶囊。
 */
export function topVoicePills(mcp, voice) {
  if (voice?.mode === "builtin") {
    const sessions = voice?.device_sessions;
    const running = typeof sessions === "number";
    const servicePill = running
      ? {
          id: "nav-builtin-service-status",
          kind: "service",
          key: "running",
          tone: "ok",
          text: "内置服务 · 运行中",
          title: "MOSS 内置语音服务正在本机运行",
        }
      : {
          id: "nav-builtin-service-status",
          kind: "service",
          key: "stopped",
          tone: "bad",
          text: "内置服务 · 未启动",
          title: "MOSS 内置语音服务未启动",
        };
    const xiaozhiPill = !running
      ? {
          id: "nav-mcp-status",
          kind: "xiaozhi",
          key: "disconnected",
          tone: "off",
          text: "小智 · 未连接",
          title: "内置语音服务未启动，小智无法连接",
        }
      : sessions > 0
        ? {
            id: "nav-mcp-status",
            kind: "xiaozhi",
            key: "connected",
            tone: "ok",
            text: sessions > 1 ? `小智 · 已连接 (${sessions}台)` : "小智 · 已连接",
            title: `已连接 ${sessions} 台小智设备`,
          }
        : {
            id: "nav-mcp-status",
            kind: "xiaozhi",
            key: "waiting_device",
            tone: "warn",
            text: "小智 · 未连接",
            title: "内置语音服务已启动，等待小智连接",
          };
    return [servicePill, xiaozhiPill];
  }

  const pill = mcpPillState(mcp, voice);
  if (pill.key === "unconfigured") {
    return [
      {
        id: "nav-mcp-status",
        kind: "official",
        key: "unconfigured",
        tone: "off",
        text: "官方小智 · 未配置",
        title: "官方小智 MCP 接入点未配置",
      },
    ];
  }
  const detail = `${mcp?.client_info ? ` · ${mcp.client_info}` : ""}${mcp?.endpoint ? ` · ${mcp.endpoint}` : ""}`;
  return [
    pill.key === "connected"
      ? {
          id: "nav-mcp-status",
          kind: "official",
          key: "connected",
          tone: "ok",
          text: "官方小智 · 已连接",
          title: `官方小智 MCP 桥：已连接${detail}`,
        }
      : {
          id: "nav-mcp-status",
          kind: "official",
          key: "disconnected",
          tone: "bad",
          text: "官方小智 · 未连接",
          title: `官方小智 MCP 桥：未连接${detail}`,
        },
  ];
}

/**
 * 语音中心状态条第一颗胶囊（内置服务 / 官方小智）：
 * 内置状态还没返回时显示“检测中”，读取出错显示“状态读取失败”，不能把未知说成“未启动”。
 */
export function voiceServicePillView({ mode, builtinStatus, builtinError = false, bridgeConnected = false, officialConfigured = false }) {
  if (mode === "builtin") {
    if (!builtinStatus) {
      return builtinError
        ? { text: "内置服务 · 状态读取失败", tone: "bad" }
        : { text: "内置服务 · 检测中", tone: "off" };
    }
    return builtinStatus.running
      ? { text: "内置服务 · 运行中", tone: "ok" }
      : { text: "内置服务 · 未启动", tone: "bad" };
  }
  if (bridgeConnected) return { text: "官方小智 · 已连接", tone: "ok" };
  return officialConfigured
    ? { text: "官方小智 · 未连接", tone: "bad" }
    : { text: "官方小智 · 未配置", tone: "off" };
}
