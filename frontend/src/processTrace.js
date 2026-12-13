/** 完整过程记录（n105 / r55；2026-12-04 n213 起默认开）设置页的纯逻辑与文案。 */

/** 偏好设置或对话记录页修改过程记录开关 / 目录 / 清空后派发的同步事件名。 */
export const PROCESS_TRACE_CHANGED_EVENT = "moss:process-trace-changed";

/** 广播完整过程记录变更事件，通知常驻面板刷新统计、列表与录音可用态。 */
export function dispatchProcessTraceChanged(detail = {}) {
  if (typeof window === "undefined" || typeof window.dispatchEvent !== "function") return;
  try {
    window.dispatchEvent(new CustomEvent(PROCESS_TRACE_CHANGED_EVENT, { detail }));
  } catch {
    // 非浏览器环境忽略
  }
}

/** 字节数 → “12.3 MB”这类短文本。 */
export function formatTraceBytes(bytes) {
  const value = Number(bytes) || 0;
  if (value < 1024) return `${value} B`;
  const units = ["KB", "MB", "GB"];
  let size = value / 1024;
  let unit = 0;
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }
  return `${size >= 100 ? size.toFixed(0) : size.toFixed(1)} ${units[unit]}`;
}

/** 保留规则文案：`retention_days` 为 0 表示永久（保留时长在语音中心“对话记录与排障”里统一选）。 */
export function processTraceKeepText(status) {
  const days = Number(status?.retention_days) || 0;
  return days > 0 ? `只保留最近 ${days} 天，不限大小` : "不按天数删除，不限大小";
}

/** 状态行：开关、占用、天数与保留规则（2026-11-23 n110 起不限大小，只按天数到期删除）。 */
export function processTraceSummary(status) {
  if (!status) return "读取中…";
  if (status.available === false) {
    const location = status.custom_dir ? "所选目录" : "保存目录";
    return status.enabled
      ? `${location}当前不可用，记录已暂停。目录恢复后继续记录，中断期间的内容不会补回。`
      : `${location}当前不可用，请接回硬盘或重新选择保存位置。`;
  }
  const keep = processTraceKeepText(status);
  const lowDisk = status.low_disk ? "磁盘剩余不足 5 GB，已暂停保存录音。" : "";
  if (!status.bytes) return `目前没有记录。${keep}。${lowDisk}`;
  return `已记录 ${status.days} 天，共 ${formatTraceBytes(status.bytes)}。${keep}。${lowDisk}`;
}

export const PROCESS_TRACE_CONFIRM =
  "打开后，MOSS 会把下面这些内容保存在当前保存位置，方便事后核对：\n" +
  "· 你对小智说话的录音、模型识别出的文字（原文和纠正后）与设备拍照看图的照片\n" +
  "· 发给大模型的完整内容（系统提示词、上下文、工具清单）和模型的原始回复\n" +
  "· 工具调用的参数与完整结果、MOSS 合成的语音、每一步耗时与诊断事件\n" +
  "· 激光生成的参数、发起方、G-code 与预览图，以及连接、确认发送、急停、审批、加工进度与结果等每一步操作\n\n" +
  "所有步骤按真实先后写成一条时间线，每一步都写明在干什么；本地判停、命令词抗噪这些模型每一步怎么判断的也会记下。" +
  "不保存任何密钥或令牌，也不会主动上传。记录不限大小（长时间使用会占较多硬盘；磁盘剩余不足 5 GB 时会暂停保存录音），保留多久在语音中心“对话记录与排障”里选（默认永久），到期自动删除，也可以随时清空。更换位置后，旧记录留在原处，需自行清理。";
