// 从语音中心等页面直达「创作画板 → AI 生图 → 账号与模型」对应功能分配行的轻量跳转提示。
// 与 voiceFocus.js 同模式：先写入 sessionStorage（目标页尚未挂载时挂载即读），再派发事件（已挂载时立刻打开）。
const GOTO_KEY = "moss_ai_registry_goto";
export const AI_REGISTRY_GOTO_EVENT = "moss:ai-registry-goto";

export function parseAiRegistryGoto(raw) {
  if (!raw || typeof raw !== "object") return null;
  return {
    slot: typeof raw.slot === "string" ? raw.slot.trim() : "",
    view: raw.view === "accounts" ? "accounts" : "slots",
  };
}

export function requestAiRegistryGoto({ slot = "", view = "slots" } = {}, storage = globalThis.sessionStorage) {
  const payload = parseAiRegistryGoto({ slot, view });
  try {
    storage?.setItem(GOTO_KEY, JSON.stringify(payload));
  } catch {
    // 存储不可用时通过同页 CustomEvent.detail 传递
  }
  globalThis.dispatchEvent?.(new CustomEvent(AI_REGISTRY_GOTO_EVENT, { detail: payload }));
}

/** 读出并清掉待处理的跳转目标；没有或格式无效返回 null。 */
export function takeAiRegistryGoto(storage = globalThis.sessionStorage) {
  try {
    const raw = storage?.getItem(GOTO_KEY);
    if (!raw) return null;
    storage.removeItem(GOTO_KEY);
    return parseAiRegistryGoto(JSON.parse(raw));
  } catch {
    return null;
  }
}
