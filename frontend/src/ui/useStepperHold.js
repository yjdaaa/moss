import { useEffect, useRef } from "react";
import { onEstopPressed } from "../shared/job/estopBus.js";

/** 按住多久后开始连续加减（毫秒）。 */
export const STEPPER_HOLD_DELAY_MS = 400;
/** 连续加减初始间隔（毫秒）。 */
export const STEPPER_REPEAT_START_MS = 150;
/** 连续加减最短间隔（毫秒）。 */
export const STEPPER_REPEAT_MIN_MS = 28;
/** 每次重复间隔缩短比例（150ms 逐步缩到 28ms）。 */
export const STEPPER_REPEAT_DECAY = 0.9;
/** 指针移动超过该像素即判定为拖滑（如手机滑动页面），立即停止长按且不改数值。 */
export const STEPPER_MOVE_CANCEL_PX = 8;

/**
 * 步进器长按控制器（纯逻辑，零 React 耦合，便于单测确定性验证全部停止条件）。
 *
 * 契约：
 * - 单击仍由浏览器 click 驱动加一格；
 * - 按住 400ms 后进入连续加减，间隔 150ms -> 28ms；
 * - 长按过或拖滑超 8px 后的紧邻一次指针 click 不再多加（键盘 detail===0 不拦截）；
 * - 松手、指针取消、移动超 8px、失去捕获、窗口失焦、页面隐藏、到上下限、变禁用、卸载、按下急停一律立即停止。
 */
export function createStepperHoldController({
  getCanStep,
  onStep,
  setTimer = (fn, ms) => globalThis.setTimeout(fn, ms),
  clearTimer = (id) => globalThis.clearTimeout(id),
  subscribeEstop = onEstopPressed,
  win = globalThis.window,
  doc = globalThis.document,
} = {}) {
  let active = null;
  let timerId = 0;
  let suppressClickDirection = null;
  let detachGlobal = null;

  const clearScheduled = () => {
    if (timerId) {
      clearTimer(timerId);
      timerId = 0;
    }
  };

  const cleanupListeners = () => {
    if (detachGlobal) {
      const fn = detachGlobal;
      detachGlobal = null;
      fn();
    }
  };

  const stop = () => {
    clearScheduled();
    cleanupListeners();
    active = null;
  };

  const tryCapture = (target, pointerId) => {
    if (!target || typeof target.setPointerCapture !== "function" || pointerId === undefined || pointerId === null) {
      return;
    }
    try {
      target.setPointerCapture(pointerId);
    } catch {
      // 合成事件或指针已释放时静默忽略
    }
  };

  const bindGlobalListeners = () => {
    cleanupListeners();
    const onWinEnd = (event) => handlePointerEnd(event);
    const onWinMove = (event) => handlePointerMove(event);
    const onBlur = () => stop();
    const onVisibility = () => {
      if (doc?.hidden) stop();
    };
    const offEstop = subscribeEstop ? subscribeEstop(stop, win) : () => {};

    win?.addEventListener?.("pointerup", onWinEnd, true);
    win?.addEventListener?.("pointercancel", onWinEnd, true);
    win?.addEventListener?.("pointermove", onWinMove, true);
    win?.addEventListener?.("blur", onBlur);
    doc?.addEventListener?.("visibilitychange", onVisibility);

    detachGlobal = () => {
      offEstop?.();
      win?.removeEventListener?.("pointerup", onWinEnd, true);
      win?.removeEventListener?.("pointercancel", onWinEnd, true);
      win?.removeEventListener?.("pointermove", onWinMove, true);
      win?.removeEventListener?.("blur", onBlur);
      doc?.removeEventListener?.("visibilitychange", onVisibility);
    };
  };

  const scheduleRepeat = (gapMs) => {
    clearScheduled();
    timerId = setTimer(() => {
      timerId = 0;
      if (!active) return;
      const dir = active.direction;
      if (!getCanStep(dir)) {
        stop();
        return;
      }
      const keepGoing = Boolean(onStep(dir));
      if (!active || !keepGoing || !getCanStep(dir)) {
        stop();
        return;
      }
      const nextGap = Math.max(STEPPER_REPEAT_MIN_MS, Math.round(gapMs * STEPPER_REPEAT_DECAY));
      scheduleRepeat(nextGap);
    }, gapMs);
  };

  const handlePointerDown = (direction, event) => {
    // 每次新的按下手势清掉上一次未消费的 click 抑制，避免误伤下一次正常单击
    suppressClickDirection = null;
    if (!event) return;
    if (event.pointerType === "mouse" && event.button !== 0) return;
    if (!getCanStep(direction)) return;

    stop();
    active = {
      direction,
      pointerId: event.pointerId,
      pointerType: event.pointerType || "mouse",
      startX: Number.isFinite(event.clientX) ? event.clientX : 0,
      startY: Number.isFinite(event.clientY) ? event.clientY : 0,
      repeated: false,
      target: event.currentTarget || null,
    };

    // 鼠标/手写笔按下即捕获；触摸指针延迟到进入连发再捕获，保证手机从按钮起手竖滑页面时可正常滚动
    if (active.pointerType !== "touch") {
      tryCapture(active.target, active.pointerId);
    }
    bindGlobalListeners();

    timerId = setTimer(() => {
      timerId = 0;
      if (!active) return;
      const dir = active.direction;
      if (!getCanStep(dir)) {
        stop();
        return;
      }
      active.repeated = true;
      suppressClickDirection = dir;
      if (active.pointerType === "touch") {
        tryCapture(active.target, active.pointerId);
      }
      const keepGoing = Boolean(onStep(dir));
      if (!active || !keepGoing || !getCanStep(dir)) {
        stop();
        return;
      }
      scheduleRepeat(STEPPER_REPEAT_START_MS);
    }, STEPPER_HOLD_DELAY_MS);
  };

  const handlePointerMove = (event) => {
    if (!active || !event) return;
    if (event.pointerId !== undefined && active.pointerId !== undefined && event.pointerId !== active.pointerId) {
      return;
    }
    const dx = (Number.isFinite(event.clientX) ? event.clientX : active.startX) - active.startX;
    const dy = (Number.isFinite(event.clientY) ? event.clientY : active.startY) - active.startY;
    if (Math.hypot(dx, dy) > STEPPER_MOVE_CANCEL_PX) {
      suppressClickDirection = active.direction;
      stop();
    }
  };

  const handlePointerEnd = (event) => {
    if (!active) return;
    if (event && event.pointerId !== undefined && active.pointerId !== undefined && event.pointerId !== active.pointerId) {
      return;
    }
    if (event?.type === "pointercancel") {
      suppressClickDirection = active.direction;
    }
    stop();
  };

  const handleLostPointerCapture = (event) => {
    if (!active) return;
    if (event && event.pointerId !== undefined && active.pointerId !== undefined && event.pointerId !== active.pointerId) {
      return;
    }
    stop();
  };

  const handleClick = (direction, event) => {
    // 键盘触发的 click（detail === 0）永远正常步进
    const isKeyboard = event && event.detail === 0;
    if (!isKeyboard && suppressClickDirection === direction) {
      suppressClickDirection = null;
      return;
    }
    suppressClickDirection = null;
    if (!getCanStep(direction)) return;
    onStep(direction);
  };

  const syncAvailability = () => {
    if (active && !getCanStep(active.direction)) {
      stop();
    }
  };

  const destroy = () => {
    stop();
    suppressClickDirection = null;
  };

  return {
    handlePointerDown,
    handlePointerMove,
    handlePointerEnd,
    handleLostPointerCapture,
    handleClick,
    stop,
    syncAvailability,
    destroy,
    isActive: () => Boolean(active),
  };
}

/**
 * React Hook：为 Stepper 的减号 / 加号按钮绑定长按连续加减与单击事件。
 * 每次计算都读最新的 `value`（绝不用闭包旧值），并同步追踪连发期间的最新值。
 */
export function useStepperHold({ value, min, max, step, disabled, onChange, stepValue }) {
  const latestRef = useRef({ value, min, max, step, disabled, onChange, stepValue });
  latestRef.current = { value, min, max, step, disabled, onChange, stepValue };

  const controllerRef = useRef(null);
  if (!controllerRef.current) {
    controllerRef.current = createStepperHoldController({
      getCanStep: (direction) => {
        const cur = latestRef.current;
        if (cur.disabled) return false;
        return direction < 0 ? cur.value > cur.min : cur.value < cur.max;
      },
      onStep: (direction) => {
        const cur = latestRef.current;
        if (cur.disabled) return false;
        const next = cur.stepValue(cur.value, direction, { min: cur.min, max: cur.max, step: cur.step });
        if (next === cur.value) return false;
        // 同步更新最新值，防止高频连发在 React 尚未完成重渲染前重复读到旧值
        cur.value = next;
        cur.onChange?.(next);
        return direction < 0 ? next > cur.min : next < cur.max;
      },
    });
  }

  const atMin = Boolean(disabled || value <= min);
  const atMax = Boolean(disabled || value >= max);

  useEffect(() => {
    controllerRef.current?.syncAvailability();
  }, [disabled, atMin, atMax]);

  useEffect(() => {
    const controller = controllerRef.current;
    return () => controller?.destroy();
  }, []);

  const bindButton = (direction) => ({
    onPointerDown: (e) => controllerRef.current.handlePointerDown(direction, e),
    onPointerMove: (e) => controllerRef.current.handlePointerMove(e),
    onPointerUp: (e) => controllerRef.current.handlePointerEnd(e),
    onPointerCancel: (e) => controllerRef.current.handlePointerEnd(e),
    onLostPointerCapture: (e) => controllerRef.current.handleLostPointerCapture(e),
    onClick: (e) => controllerRef.current.handleClick(direction, e),
    onContextMenu: (e) => e.preventDefault(),
  });

  return { bindButton, stop: () => controllerRef.current?.stop() };
}
