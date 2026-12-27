/**
 * 三处 `confirm_send`（HomePage 工作台、DrawPage 创意画板、AiPreviewCenter AI 预览窗）
 * 真正共用的纯函数：请求载荷构造、异通道未连接拦截文案、失败响应解析、发送警告提取。
 *
 * 三条确认流程本身差异很大（工作台有后台落盘轮询/SHA 比对/自动握手；画板有指纹防重发勾选/SD 脱机；
 * AI 预览窗有严格模式现场确认卡/目标漂移重置），各自保留在页面内，不做大一统 React Hook，
 * 避免隐藏安全门禁。
 */
import { connectedTargetMismatch, describeConnectedTargetKey } from "../device/deviceConnection.js";
import { drawTargetLabel, drawTargetReady } from "../engrave/drawConnection.js";

export const PREVIEW_MACHINE_MISMATCH_CODE = "preview_machine_mismatch";
export const PREVIEW_MACHINE_MISMATCH_TITLE = "目标机器不一致 · 请重新生成预览";

const DEFAULT_CHANNEL_MISMATCH_HINT = "。请在连接面板切回已连接的通道，或先连接所选通道后再试。";

function isPlainRecord(value) {
  return Boolean(value && typeof value === "object" && !Array.isArray(value));
}

/** 当前是否处于空跑模式（兼容 `enabled` 与 `active` 两种字段名）。 */
export function isDryRunEnabled(dryRunStatus) {
  return Boolean(dryRunStatus?.enabled || dryRunStatus?.active);
}

/**
 * 确认框打开期间或自动连接期间空跑状态发生变化时的拦截说明；一致返回空串。
 * 空跑从开变关会直接变成真出光，必须作废重确认；从关变开同样与确认内容不符，要求重确认。
 */
export function dryRunChangedDuringConfirmReason(dryRunAtConfirm, currentDryRunStatus) {
  const expected = Boolean(dryRunAtConfirm);
  const current = isDryRunEnabled(currentDryRunStatus);
  if (expected === current) return "";
  if (expected && !current) {
    return "确认期间空跑模式已关闭或到期，本次发送已作废以避免真出光；请重新核对确认后再操作。";
  }
  return "确认期间空跑模式已开启，与确认时的状态不一致，本次发送已作废；请重新核对确认后再操作。";
}

/**
 * 构造 `/api/workflow` 的 `confirm_send` 载荷：锁定 `action: "confirm_send"`、`workflow_id` 与 `confirmed: true`，
 * 防止透传字段误覆盖门禁标志。各调用方在进入发送 `try` 前已完成空 `workflow_id` 校验，这里不抛错以免被 `catch` 误判为“状态未知”。
 */
export function buildConfirmSendPayload(workflowId, connectionFields, extras = null) {
  const id = String(workflowId ?? "").trim();
  const payload = {
    action: "confirm_send",
    workflow_id: id,
    confirmed: true,
    ...(isPlainRecord(connectionFields) ? connectionFields : {}),
    ...(isPlainRecord(extras) ? extras : {}),
  };
  payload.action = "confirm_send";
  payload.workflow_id = id;
  payload.confirmed = true;
  return payload;
}

/**
 * 后端当前已连接的是另一条通道时返回拦截说明；一致或未连接返回空串。
 */
export function connectedChannelMismatchReason(
  connectionStatus,
  form,
  { selectedLabel = "", hint = DEFAULT_CHANNEL_MISMATCH_HINT } = {},
) {
  const elsewhereKey = connectedTargetMismatch(connectionStatus, form);
  if (!elsewhereKey) return "";
  const { modeLabel, targetText } = describeConnectedTargetKey(elsewhereKey);
  const selected =
    selectedLabel || (drawTargetReady(form) ? drawTargetLabel(form) : "未填写完整的通道");
  return `当前连着的是${modeLabel} ${targetText}，但所选通道是 ${selected}${hint}`;
}

/**
 * 解析 `confirm_send` 非成功响应：统一识别 409 `preview_machine_mismatch`（仅 409 + 精确错误码）
 * 与后端文字原因，避免非字符串或空白 `result` 泄露到弹窗和日志。
 */
export function parseConfirmSendError(res, fallbackMessage = "发送失败") {
  const data = res && typeof res === "object" && "data" in res ? res.data : res;
  const status = typeof res?.status === "number" ? res.status : null;
  const errorCode = typeof data?.detail?.error_code === "string" ? data.detail.error_code.trim() : "";
  const isMachineMismatch = status === 409 && errorCode === PREVIEW_MACHINE_MISMATCH_CODE;
  const rawMessage = typeof data?.result === "string" ? data.result.trim() : "";
  return {
    kind: isMachineMismatch ? PREVIEW_MACHINE_MISMATCH_CODE : "rejected",
    status,
    errorCode,
    message: rawMessage || fallbackMessage,
    title: isMachineMismatch ? PREVIEW_MACHINE_MISMATCH_TITLE : "发送失败",
  };
}

/**
 * 提取 `confirm_send` 响应里的 `send_result.warnings`，仅保留去空白后的非空字符串。
 */
export function extractConfirmSendWarnings(resOrData) {
  const data = resOrData && typeof resOrData === "object" && "data" in resOrData ? resOrData.data : resOrData;
  const raw = data?.result?.send_result?.warnings;
  if (!Array.isArray(raw)) return [];
  return raw.map((item) => (typeof item === "string" ? item.trim() : "")).filter(Boolean);
}
