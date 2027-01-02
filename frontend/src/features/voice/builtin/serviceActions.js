import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
export function serviceActions({ status, act }) {
  const sessions = Array.isArray(status.sessions) ? status.sessions : [];
  const copyOta = async (url = status.ota_url, label = "设备 OTA 地址") => {
    if (!url) return;
    try {
      await navigator.clipboard.writeText(url);
      await showAlert(`${label}已复制，粘贴到设备配网页面即可`, { title: "已复制", tone: "success" });
    } catch {
      await showAlert("无法访问剪贴板，请手动选中地址复制", { title: "复制失败", tone: "error" });
    }
  };
  const stopService = async () => {
    const online = sessions.length;
    const effect = online > 0 ? `当前 ${online} 台在线设备会被断开，对话立即中断` : "当前没有设备在线";
    const ok = await showConfirm(`${effect}；设备要等服务重新启动后才会自动重连。停止不会删除任何设置。`, {
      title: "停止内置语音服务？",
      tone: "warning",
      danger: true,
      defaultFocus: "cancel",
      confirmText: online > 0 ? `停止并断开 ${online} 台` : "停止服务",
    });
    if (ok) await act("停止内置服务", () => voiceApi.builtinStop());
  };
  return { sessions, copyOta, stopService };
}
