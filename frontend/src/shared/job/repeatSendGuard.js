/**
 * Browser-only repeat-send acknowledgement for identical draw content fingerprints.
 * Does not replace backend confirmed=true / material freeze / gcode SHA gates.
 */

import { isApprovalRequiredResponse } from "./approvalState.js";

export const LAST_ACCEPTED_FINGERPRINT_KEY = "laserLab.repeatSend.v1.lastAcceptedFingerprint";

const HEX64 = /^[0-9a-f]{64}$/;

export function isFullContentFingerprint(value) {
  return typeof value === "string" && HEX64.test(value);
}

export function normalizeContentFingerprint(value) {
  if (value == null || value === "") return "";
  const text = String(value).trim().toLowerCase();
  return isFullContentFingerprint(text) ? text : "";
}

/**
 * After a successful preview response: set current fingerprint and clear this-session ack.
 * Does not clear last accepted fingerprint.
 */
export function applyPreviewFingerprintSuccess(state, responseFingerprint) {
  const current = normalizeContentFingerprint(responseFingerprint);
  return {
    ...state,
    currentFingerprint: current,
    movedMaterialAcknowledged: false,
  };
}

export function setMovedMaterialAcknowledged(state, acknowledged) {
  return { ...state, movedMaterialAcknowledged: Boolean(acknowledged) };
}

/**
 * Whether confirm UI must require the "moved material/origin" checkbox.
 */
export function requiresMovedMaterialAcknowledgement(state) {
  const current = normalizeContentFingerprint(state?.currentFingerprint);
  const last = normalizeContentFingerprint(state?.lastAcceptedFingerprint);
  if (state?.design && isRepeatDesign(state.design, last)) return true;
  if (!current || !last) return false;
  return current === last;
}

/**
 * Whether the user may submit confirm_send for the current fingerprint.
 */
export function canSubmitConfirmSend(state) {
  if (!requiresMovedMaterialAcknowledgement(state)) return true;
  return Boolean(state?.movedMaterialAcknowledged);
}

/**
 * Nested send acceptance: outer success alone is not enough.
 * Require send_result.success === true and workflow status sending|completed.
 */
export function isNestedSenderAccepted(confirmResponse) {
  if (!confirmResponse || confirmResponse.success !== true || isApprovalRequiredResponse(confirmResponse)) {
    return false;
  }
  const result = confirmResponse.result || {};
  const sendResult = result.send_result || result.sendResult || {};
  if (sendResult.success !== true) return false;
  const workflow = result.workflow || result;
  const status = String(workflow.status || result.status || "").trim().toLowerCase();
  return status === "sending" || status === "completed";
}

/** 上一次确认已开刻的刀路 SHA（工作台、写字照片、AI 预览窗用来判断是不是同一份）。 */
export const LAST_SENT_SHA_KEY = "laser-forge-last-sent-sha256";

const launchedDesignListeners = new Set();
let freezeCount = 0;
// 任务编号 → 是哪一次开刻说不准（按冻结先后）
const uncertainOrder = new Map();

/**
 * 点开刻那一刻把这份图案的指纹、刀路 SHA 与启动编号冻结在一起。
 * 之后用户可能已经在画下一件，登记时只认这份，不读当前画布。
 */
export function freezeLaunchedDesign({ launchId = "", workflowId = "", record = null, fingerprint = "" } = {}) {
  return {
    launchId,
    workflowId,
    fingerprint: normalizeContentFingerprint(record?.draw_lab?.content_fingerprint)
      || normalizeContentFingerprint(fingerprint),
    gcodeSha: recordGcodeSha(record),
    registered: false,
    order: ++freezeCount,
  };
}

function recordGcodeSha(record) {
  return String(record?.confirmation_snapshot?.gcode_sha256 || record?.artifacts?.gcode_sha256 || record?.gcode_sha256 || "").trim();
}

// 同一页面内可能同时有多份审批。存储不可用时仍保留会话中的全部登记。
const sessions = new WeakMap();
function history() {
  let storage;
  try { storage = globalThis.localStorage; } catch { /* 仅保留本次会话 */ }
  const key = storage || globalThis;
  if (!sessions.has(key)) sessions.set(key, new Set());
  const seen = sessions.get(key);
  try {
    for (const name of [LAST_ACCEPTED_FINGERPRINT_KEY, LAST_SENT_SHA_KEY]) {
      const value = storage?.getItem(name);
      if (value) seen.add(value.toLowerCase());
    }
  } catch { /* 存储受限 */ }
  return seen;
}

export function isUncertainDesign(design) {
  return history().has("uncertain:" + design.workflowId);
}

export function isRepeatDesign({ workflowId, fingerprint, gcodeSha }, previous = "") {
  const seen = history();
  if (workflowId && seen.has("uncertain:" + workflowId)) return true;
  return [fingerprint, gcodeSha].some((v) => v && (seen.has(v.toLowerCase()) || v.toLowerCase() === String(previous || "").trim().toLowerCase()));
}

/**
 * 登记“这份已经开刻过”（或说不准开没开刻），下次再刻同一份必须勾选“我已经换了料，或挪了位置”。
 * 直接成功、轮询首次确认已启动、审批后开始执行都走这里，同一份只登记一次。
 * `record` 是后端返回的同一任务记录，只用来补上点开刻时还没算好的 SHA。
 */
export function registerLaunchedDesign(design, record = null) {
  if (!design) return;
  const uncertainKey = "uncertain:" + design.workflowId;
  const order = design.order ?? 0;
  const unsureOrder = uncertainOrder.get(design.workflowId) ?? 0;
  if (record?.launch?.state === "indeterminate") {
    history().add(uncertainKey);
    uncertainOrder.set(design.workflowId, Math.max(unsureOrder, order));
  } else if (order >= unsureOrder) {
    // 已确认开刻：接着刻要保持原位，不能再要求挪料。更早一次的回音晚到时，不能替后一次作证
    history().delete(uncertainKey);
  }
  if (design.registered) return;
  if (!design.fingerprint) design.fingerprint = normalizeContentFingerprint(record?.draw_lab?.content_fingerprint);
  if (!design.gcodeSha) design.gcodeSha = recordGcodeSha(record);
  const { fingerprint, gcodeSha } = design;
  if (!fingerprint && !gcodeSha) return;
  design.registered = true;
  const seen = history();
  if (fingerprint) seen.add(fingerprint);
  if (gcodeSha) seen.add(gcodeSha.toLowerCase());
  try {
    const storage = globalThis.localStorage;
    if (gcodeSha) storage?.setItem(LAST_SENT_SHA_KEY, gcodeSha);
    const accepted = fingerprint || normalizeContentFingerprint(gcodeSha);
    if (accepted) storage?.setItem(LAST_ACCEPTED_FINGERPRINT_KEY, accepted);
  } catch {
    // 存储受限时仅在当前会话生效
  }
  for (const listener of [...launchedDesignListeners]) listener(design);
}

/** 订阅登记：各页面据此更新自己手里的“上次刻过哪份”。返回取消函数。 */
export function onLaunchedDesign(listener) {
  launchedDesignListeners.add(listener);
  return () => launchedDesignListeners.delete(listener);
}

export function loadLastAcceptedFingerprint(storage) {
  if (!storage || typeof storage.getItem !== "function") return "";
  try {
    return normalizeContentFingerprint(storage.getItem(LAST_ACCEPTED_FINGERPRINT_KEY));
  } catch (_err) {
    return "";
  }
}

export function createRepeatSendState(storage = null) {
  return {
    currentFingerprint: "",
    lastAcceptedFingerprint: loadLastAcceptedFingerprint(storage),
    movedMaterialAcknowledged: false,
  };
}
