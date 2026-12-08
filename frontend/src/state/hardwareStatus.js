/**
 * 顶栏“硬件”胶囊：显示当前激光机连接状态与最近连接时间。
 * 空闲时低频巡检串口拔线（零打开端口）与 Wi-Fi 在线状态，断连后自动回落为未连接。
 */
export function hardwarePillView(status) {
  if (status?.connected === null) {
    const timePrefix = status.checkedAt
      ? `${new Date(status.checkedAt).toLocaleTimeString("zh-CN", { hour12: false })}：`
      : "";
    return {
      online: false,
      tone: "warn",
      text: "硬件 · 状态未知",
      title: `${timePrefix}${status.summary || "任务进行中或待确认停机，暂停空闲在线检测"}；点击打开设备连接面板查看`,
    };
  }
  if (!status?.checkedAt) {
    return {
      online: false,
      tone: "off",
      text: "硬件 · 未连接",
      title: "尚未连接激光雕刻机；点击打开设备连接面板",
    };
  }
  const time = new Date(status.checkedAt).toLocaleTimeString("zh-CN", { hour12: false });
  if (status.connected) {
    const modeNote =
      status.mode === "serial" ? "USB 串口" : status.mode === "network" ? "Wi-Fi 网络" : "";
    const via = modeNote ? `已通过${modeNote}连接` : "已连接";
    return {
      online: true,
      tone: "ok",
      text: "硬件 · 已连接",
      title: `${time} ${via}（空闲时自动检测掉线）；点击打开设备连接面板查看、切换或断开`,
    };
  }
  return {
    online: false,
    tone: "bad",
    text: "硬件 · 未连接",
    title: `${time}：${status.summary || "未连接"}。点击打开设备连接面板重新连接`,
  };
}
