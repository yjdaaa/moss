/**
 * “急停被按下”广播（2026-12-24）：只通知界面放弃还没发出去的操作，不参与停机。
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
 * 每按一次急停算一轮。结果弹窗据此判断新旧：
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
