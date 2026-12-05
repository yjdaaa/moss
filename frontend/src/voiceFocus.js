// 从语音中心以外的地方跳到语音中心的某一处（2026-11-07 n67：独立安全窗口取消后，
// 全局审批卡的“去审批”改为跳到“隐私与家居 → 家居 → 家居审批”）。
// 只是导航提示：先写进 sessionStorage（目标页面尚未挂载时由它在挂载时读取），再广播事件
// （页面已经打开时立即响应）。不携带任何数据。
const KEY = "moss_voice_focus";
export const VOICE_FOCUS_EVENT = "moss:voice-focus";
export const HOME_APPROVALS = "home-approvals";
export const LASER_BENCH = "laser-bench";

export function requestVoiceFocus(target, storage = globalThis.sessionStorage) {
  try {
    storage?.setItem(KEY, target);
  } catch {
    // 存储不可用时只靠事件
  }
  globalThis.dispatchEvent?.(new CustomEvent(VOICE_FOCUS_EVENT, { detail: target }));
}

export function peekVoiceFocus(storage = globalThis.sessionStorage) {
  try {
    return storage?.getItem(KEY) || "";
  } catch {
    return "";
  }
}

export function clearVoiceFocus(target, storage = globalThis.sessionStorage) {
  try {
    if (storage?.getItem(KEY) === target) storage.removeItem(KEY);
  } catch {
    // 忽略
  }
}

// 全局提示的“去语音中心某个分组”（融合技术书 r89）：同样只是导航提示。
// 语音中心页是懒加载的：已打开就用事件立即响应，还没打开则先把目标存进 sessionStorage，页面挂载时读取并清掉。
const GOTO_KEY = "moss_voice_goto";
const GOTO_EVENT = "moss:voice-goto";

export function requestVoiceGoto({ tab, group = "", target = "" }, storage = globalThis.sessionStorage) {
  try {
    storage?.setItem(GOTO_KEY, JSON.stringify({ tab, group, target }));
  } catch {
    // 存储不可用时只靠事件（页面已经打开时仍然有效）
  }
  globalThis.dispatchEvent?.(new CustomEvent(GOTO_EVENT, { detail: { tab, group, target } }));
}

/** 读出并清掉待处理的跳转目标；没有或读不懂返回 null。 */
export function takeVoiceGoto(storage = globalThis.sessionStorage) {
  try {
    const raw = storage?.getItem(GOTO_KEY);
    if (!raw) return null;
    storage.removeItem(GOTO_KEY);
    const value = JSON.parse(raw);
    return value && typeof value.tab === "string" ? { tab: value.tab, group: String(value.group || ""), target: String(value.target || "") } : null;
  } catch {
    return null;
  }
}
