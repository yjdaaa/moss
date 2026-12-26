/**
 * 顶栏常驻急停（技术书 §9.5.5 A）：与各页面原有急停 / 取消按钮调用同一安全动作。
 *
 * 顶栏不持有任务状态，所以通过事件把请求交给当前页面：
 * - 页面用 onEmergencyStop 注册处理函数；处理函数返回 true 表示它确实对一个任务发起了停止；
 * - requestEmergencyStop 返回是否有页面处理。没有页面处理时由调用方提示用户使用硬件急停，
 *   绝不假装已经停机。
 */
export const ESTOP_EVENT = "moss:estop-request";

export function requestEmergencyStop(targetOrOptions = globalThis.window, maybeOptions = {}) {
  const isEventTarget =
    targetOrOptions && typeof targetOrOptions.dispatchEvent === "function";
  const target = isEventTarget ? targetOrOptions : globalThis.window;
  const options = isEventTarget ? maybeOptions : targetOrOptions || {};
  // 调用方可传入自己的集合，事后查看各页面认领了哪些设备目标（顶栏据此判断已连接设备是否已被覆盖）
  const claimedTargets = options?.claimedTargets instanceof Set ? options.claimedTargets : new Set();
  const detail = {
    handled: false,
    stoppedJob: options?.stoppedJob || null,
    // 顶栏按下那一刻连着的设备（没连着为 null）；没有这个快照时为 undefined，由页面在按下时现读
    connectedTarget: options?.connectedTarget,
    isTargetHandled: (key) => claimedTargets.has(key),
    claimTarget(key) {
      if (!key || claimedTargets.has(key)) return false;
      claimedTargets.add(key);
      return true;
    },
  };
  if (target?.dispatchEvent) {
    target.dispatchEvent(new CustomEvent(ESTOP_EVENT, { detail }));
  }
  return detail.handled || claimedTargets.size > 0;
}

/**
 * “急停被按下”广播（2026-12-24）：只通知界面放弃还没发出去的操作，不参与停机，也不认领设备。
 * - 等待确认的弹窗用 onEstopPressed 关掉自己；
 * - 点确认后还要等落盘 / 握手才发请求的流程，用 estopPressCount 前后对比，变了就不再发送。
 */
export const ESTOP_PRESSED_EVENT = "moss:estop-pressed";

let pressCount = 0;

export function announceEstopPressed(target = globalThis.window) {
  pressCount += 1;
  target?.dispatchEvent?.(new Event(ESTOP_PRESSED_EVENT));
}

/**
 * 一次真正发出去的急停算一轮（上一轮还没返回时再按不算新的一轮）。结果弹窗据此判断新旧：
 * 新一轮的结果顶替旧结果，同一轮里不同设备的结果互不顶替。
 */
let runId = 0;

export function beginEstopRun() {
  runId += 1;
  return runId;
}

export function currentEstopRun() {
  return runId;
}

export function estopPressCount() {
  return pressCount;
}

export function onEstopPressed(handler, target = globalThis.window) {
  if (!target?.addEventListener) return () => {};
  target.addEventListener(ESTOP_PRESSED_EVENT, handler);
  return () => target.removeEventListener(ESTOP_PRESSED_EVENT, handler);
}

export function onEmergencyStop(handler, target = globalThis.window, { byTarget = false } = {}) {
  if (!target?.addEventListener) return () => {};
  const listener = (event) => {
    if (event.detail?.handled && !byTarget) return;
    if (handler(event.detail) === true) event.detail.handled = true;
  };
  target.addEventListener(ESTOP_EVENT, listener);
  return () => target.removeEventListener(ESTOP_EVENT, listener);
}
