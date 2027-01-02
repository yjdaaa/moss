/**
 * 归一化后端 `/api/system/info` 或 `/api/connection/check` 返回的控制器实时状态（r101）。
 */
export function normalizeLiveMachineStatus(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const state = typeof raw.state === "string" ? raw.state.trim() : "";
  if (!state) return null;
  return {
    target_key: typeof raw.target_key === "string" ? raw.target_key.trim() : "",
    mode: typeof raw.mode === "string" ? raw.mode.trim() : "",
    state,
    ...(typeof raw.unlock_token === "string" ? { unlock_token: raw.unlock_token } : {}),
    activity: typeof raw.activity === "string" ? raw.activity : "unknown",
    busy: Boolean(raw.busy),
    non_idle: Boolean(raw.non_idle),
    local_active: Boolean(raw.local_active),
    local_workflow_id: typeof raw.local_workflow_id === "string" ? raw.local_workflow_id : null,
    deferred_handshake: Boolean(raw.deferred_handshake),
    label_zh: typeof raw.label_zh === "string" && raw.label_zh.trim() ? raw.label_zh.trim() : state,
    mpos: Array.isArray(raw.mpos) && raw.mpos.length >= 2 ? raw.mpos : null,
    wpos: Array.isArray(raw.wpos) && raw.wpos.length >= 2 ? raw.wpos : null,
    wco: Array.isArray(raw.wco) && raw.wco.length >= 2 ? raw.wco : null,
    feed_rate: Number.isFinite(raw.feed_rate) ? Number(raw.feed_rate) : null,
    spindle_speed: Number.isFinite(raw.spindle_speed) ? Number(raw.spindle_speed) : null,
    overrides: Array.isArray(raw.overrides) && raw.overrides.length === 3 ? raw.overrides : null,
    pins: typeof raw.pins === "string" ? raw.pins : "",
    line_number: Number.isFinite(raw.line_number) ? Number(raw.line_number) : null,
    sd_percent: Number.isFinite(raw.sd_percent) ? Number(raw.sd_percent) : null,
    sd_path: typeof raw.sd_path === "string" && raw.sd_path.trim() ? raw.sd_path.trim() : null,
    raw: typeof raw.raw === "string" ? raw.raw : "",
    updated_at_ms: Number(raw.updated_at_ms) || 0,
  };
}

/**
 * 提取实时坐标、速度与激光功率的一行紧凑白话摘要（如 `X 35.2 / Y 18.4 mm · 速度 1600 mm/min · 功率 S900`）。
 */
export function formatLiveMachineMetrics(live) {
  if (!live || typeof live !== "object") return "";
  const parts = [];
  const coords = Array.isArray(live.wpos) ? live.wpos : Array.isArray(live.mpos) ? live.mpos : null;
  if (coords && Number.isFinite(Number(coords[0])) && Number.isFinite(Number(coords[1]))) {
    const x = Number(coords[0]).toFixed(1);
    const y = Number(coords[1]).toFixed(1);
    const zNum = Number(coords[2]);
    const zText = Number.isFinite(zNum) && Math.abs(zNum) >= 0.05 ? ` / Z ${zNum.toFixed(1)}` : "";
    parts.push(`X ${x} / Y ${y}${zText} mm`);
  }
  if (Number.isFinite(live.feed_rate) && live.feed_rate > 0) {
    parts.push(`速度 ${Math.round(live.feed_rate)} mm/min`);
  }
  if (Number.isFinite(live.spindle_speed) && live.spindle_speed > 0) {
    parts.push(`功率 S${Math.round(live.spindle_speed)}`);
  }
  return parts.join(" · ");
}

/**
 * 判断激光机是否正被其他设备或脱机 SD 任务占用（本机无在途任务但控制器报告正在运动/保持/安全门开/SD 运行）。
 * 报警（`Alarm`）不算 `busy`，仍保留解除报警 `$X` 与回零 `$H`。
 */
export function isExternalMachineBusy(connectionStatus, hasLocalInflightJob = false) {
  if (hasLocalInflightJob) return false;
  if (!connectionStatus?.connected) return false;
  const live = connectionStatus.liveStatus;
  return Boolean(live?.busy && !live?.local_active);
}

export function externalMachineBusyReason(connectionStatus) {
  const live = connectionStatus?.liveStatus;
  if (!live) return "激光机正在运行中，请等待完成后再操作";
  const metrics = formatLiveMachineMetrics(live);
  return metrics
    ? `激光机${live.label_zh || "正在运行"}（${metrics}），请等待空闲后再操作`
    : `激光机${live.label_zh || "正在运行"}，请等待空闲后再操作`;
}

function livePillDescriptor(live) {
  if (!live?.non_idle) return null;
  if (typeof live.sd_percent === "number") {
    return { text: `雕刻机 · SD 加工 ${Math.round(live.sd_percent)}%`, tone: "ok" };
  }
  const st = String(live.state || "");
  if (st === "Run" || st === "Starting") return { text: "雕刻机 · 加工中", tone: "ok" };
  if (st === "Jog") return { text: "雕刻机 · 移头中", tone: "ok" };
  if (st === "Home") return { text: "雕刻机 · 回零中", tone: "ok" };
  if (st.startsWith("Hold")) return { text: "雕刻机 · 暂停中", tone: "warn" };
  if (st.startsWith("Door")) return { text: "雕刻机 · 门已开", tone: "warn" };
  if (st === "Alarm") return { text: "雕刻机 · 报警", tone: "bad" };
  return { text: `雕刻机 · ${live.label_zh || st}`, tone: "warn" };
}

/**
 * 顶栏与语音中心“雕刻机”胶囊：显示当前激光雕刻机连接状态、多设备同步的实时工作动态与最近连接时间。
 * 空闲时显示“雕刻机 · 已连接”；另一台设备或 SD 卡正在加工/移头/回零/暂停/报警时实时切换文案并在悬停提示展示实时坐标与功率。
 */
export function hardwarePillView(status) {
  if (status?.connected === null) {
    const timePrefix = status.checkedAt
      ? `${new Date(status.checkedAt).toLocaleTimeString("zh-CN", { hour12: false })}：`
      : "";
    return {
      online: false,
      tone: "warn",
      text: "雕刻机 · 状态未知",
      title: `${timePrefix}${status.summary || "任务进行中或待确认停机，暂停空闲在线检测"}；点击打开设备连接面板查看`,
    };
  }
  if (!status?.checkedAt) {
    return {
      online: false,
      tone: "off",
      text: "雕刻机 · 未连接",
      title: "尚未连接激光雕刻机；点击打开设备连接面板",
    };
  }
  const time = new Date(status.checkedAt).toLocaleTimeString("zh-CN", { hour12: false });
  if (status.connected) {
    const modeNote =
      status.mode === "serial" ? "USB 串口" : status.mode === "network" ? "Wi-Fi 网络" : "";
    const via = modeNote ? `已通过${modeNote}连接` : "已连接";
    const liveDesc = livePillDescriptor(status.liveStatus);
    if (liveDesc) {
      const metrics = formatLiveMachineMetrics(status.liveStatus);
      const detail = [status.liveStatus.label_zh, metrics].filter(Boolean).join(" · ");
      return {
        online: true,
        tone: liveDesc.tone,
        text: liveDesc.text,
        title: `${time} ${via}${detail ? ` · ${detail}` : ""}；点击打开设备连接面板查看`,
      };
    }
    return {
      online: true,
      tone: "ok",
      text: "雕刻机 · 已连接",
      title: `${time} ${via}（持久在线并自动同步激光机状态）；点击打开设备连接面板查看、切换或断开`,
    };
  }
  return {
    online: false,
    tone: "bad",
    text: "雕刻机 · 未连接",
    title: `${time}：${status.summary || "未连接"}。点击打开设备连接面板重新连接`,
  };
}
