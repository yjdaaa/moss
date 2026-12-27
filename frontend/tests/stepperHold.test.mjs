import assert from "node:assert/strict";
import test from "node:test";
import { announceEstopPressed, onEstopPressed } from "../src/shared/job/estopBus.js";
import {
  STEPPER_HOLD_DELAY_MS,
  STEPPER_MOVE_CANCEL_PX,
  STEPPER_REPEAT_MIN_MS,
  STEPPER_REPEAT_START_MS,
  createStepperHoldController,
} from "../src/ui/useStepperHold.js";
import { getViteSsrServer } from "./_viteSsr.mjs";

function createFakeTimers() {
  let now = 0;
  let nextId = 1;
  const tasks = new Map();
  return {
    now: () => now,
    setTimer: (fn, ms) => {
      const id = nextId++;
      tasks.set(id, { id, fn, at: now + ms, delay: ms });
      return id;
    },
    clearTimer: (id) => {
      tasks.delete(id);
    },
    pendingCount: () => tasks.size,
    nextDelay: () => {
      let best = null;
      for (const t of tasks.values()) {
        if (!best || t.at < best.at) best = t;
      }
      return best ? best.delay : null;
    },
    advanceBy: (ms) => {
      const target = now + ms;
      while (true) {
        let next = null;
        for (const t of tasks.values()) {
          if (t.at <= target && (!next || t.at < next.at)) next = t;
        }
        if (!next) break;
        tasks.delete(next.id);
        now = next.at;
        next.fn();
      }
      now = target;
    },
  };
}

function createMockEventTarget() {
  const map = new Map();
  return {
    hidden: false,
    addEventListener(type, fn) {
      if (!map.has(type)) map.set(type, new Set());
      map.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      map.get(type)?.delete(fn);
    },
    dispatchEvent(event) {
      for (const fn of [...(map.get(event.type) || [])]) fn(event);
    },
    listenerCount(type) {
      return map.get(type)?.size || 0;
    },
  };
}

function makeHarness({ initial = 10, min = 0, max = 100, step = 1, disabled = false } = {}) {
  const timers = createFakeTimers();
  const win = createMockEventTarget();
  const doc = createMockEventTarget();
  const state = { value: initial, min, max, step, disabled, steps: [] };
  const ctrl = createStepperHoldController({
    getCanStep: (dir) => !state.disabled && (dir < 0 ? state.value > state.min : state.value < state.max),
    onStep: (dir) => {
      if (state.disabled) return false;
      const next = Math.min(state.max, Math.max(state.min, state.value + dir * state.step));
      if (next === state.value) return false;
      state.value = next;
      state.steps.push(next);
      return dir < 0 ? next > state.min : next < state.max;
    },
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
    subscribeEstop: onEstopPressed,
    win,
    doc,
  });
  return { timers, win, doc, state, ctrl };
}

test("单击由 click 加一格，长按 400ms 起跳并从 150ms 加速到 28ms，长按后 click 不多加", () => {
  const { timers, state, ctrl } = makeHarness({ initial: 10, min: 0, max: 500, step: 1 });

  // 1. 普通单击（按下 80ms 松手，触发 click）
  ctrl.handlePointerDown(1, { button: 0, pointerId: 1, pointerType: "mouse", clientX: 50, clientY: 50 });
  timers.advanceBy(80);
  assert.equal(state.value, 10, "400ms 之前尚未进入连发，不提前改值");
  ctrl.handlePointerEnd({ type: "pointerup", pointerId: 1 });
  ctrl.handleClick(1, { detail: 1 });
  assert.equal(state.value, 11, "普通单击由 click 精确加一格");

  // 2. 长按：400ms 起跳，间隔从 150ms 逐步缩到 28ms，始终读最新值
  const recordedDelays = [];
  ctrl.handlePointerDown(1, { button: 0, pointerId: 2, pointerType: "mouse", clientX: 50, clientY: 50 });
  assert.equal(timers.nextDelay(), STEPPER_HOLD_DELAY_MS);
  timers.advanceBy(STEPPER_HOLD_DELAY_MS);
  assert.equal(state.value, 12, "400ms 整触发第一次长按步进");
  assert.equal(timers.nextDelay(), STEPPER_REPEAT_START_MS);

  for (let i = 0; i < 25; i += 1) {
    const d = timers.nextDelay();
    recordedDelays.push(d);
    timers.advanceBy(d);
  }
  assert.equal(recordedDelays[0], STEPPER_REPEAT_START_MS);
  assert.ok(recordedDelays[1] < recordedDelays[0], "间隔应逐步缩短");
  assert.equal(recordedDelays.at(-1), STEPPER_REPEAT_MIN_MS, "最短间隔应稳定在 28ms");
  const valueAtRelease = state.value;
  assert.equal(valueAtRelease, 12 + 25, "连发每次必须基于最新值递进，不能读闭包旧值");

  // 松手后紧邻的指针 click 必须被吞掉，不多加一格
  ctrl.handlePointerEnd({ type: "pointerup", pointerId: 2 });
  assert.equal(ctrl.isActive(), false);
  ctrl.handleClick(1, { detail: 1 });
  assert.equal(state.value, valueAtRelease, "长按后的那次 click 不得再多加一格");

  // 键盘回车/空格（detail === 0）永远正常步进；下一次重新单击也正常步进
  ctrl.handleClick(1, { detail: 0 });
  assert.equal(state.value, valueAtRelease + 1);
  ctrl.handlePointerDown(1, { button: 0, pointerId: 3, pointerType: "mouse", clientX: 50, clientY: 50 });
  ctrl.handlePointerEnd({ type: "pointerup", pointerId: 3 });
  ctrl.handleClick(1, { detail: 1 });
  assert.equal(state.value, valueAtRelease + 2);
});

test("长按各种停止条件全部生效：松手、取消、移超 8px、失捕获、失焦、隐藏、到上下限、变禁用、卸载、急停", () => {
  // 1. 指针移动超过 8px（如手机从按钮起手滑动页面）立刻停，且随后 click 也不改值
  {
    const { timers, state, ctrl } = makeHarness({ initial: 20 });
    ctrl.handlePointerDown(1, { button: 0, pointerId: 1, pointerType: "touch", clientX: 100, clientY: 100 });
    timers.advanceBy(100);
    ctrl.handlePointerMove({ pointerId: 1, clientX: 100, clientY: 100 + STEPPER_MOVE_CANCEL_PX + 2 });
    assert.equal(ctrl.isActive(), false, "移动超过 8px 应立刻停下");
    timers.advanceBy(1000);
    ctrl.handleClick(1, { detail: 1 });
    assert.equal(state.value, 20, "滑屏超过 8px 不得改动数值");
  }

  // 2. 指针取消（pointercancel）
  {
    const { timers, state, ctrl } = makeHarness({ initial: 20 });
    ctrl.handlePointerDown(1, { button: 0, pointerId: 1, pointerType: "touch", clientX: 10, clientY: 10 });
    timers.advanceBy(STEPPER_HOLD_DELAY_MS);
    assert.equal(state.value, 21);
    ctrl.handlePointerEnd({ type: "pointercancel", pointerId: 1 });
    assert.equal(ctrl.isActive(), false);
    timers.advanceBy(1000);
    assert.equal(state.value, 21);
  }

  // 3. 失去指针捕获（lostpointercapture）
  {
    const { timers, state, ctrl } = makeHarness({ initial: 20 });
    ctrl.handlePointerDown(1, { button: 0, pointerId: 7, pointerType: "mouse", clientX: 10, clientY: 10 });
    timers.advanceBy(STEPPER_HOLD_DELAY_MS);
    assert.equal(state.value, 21);
    ctrl.handleLostPointerCapture({ pointerId: 7 });
    assert.equal(ctrl.isActive(), false);
    timers.advanceBy(1000);
    assert.equal(state.value, 21);
  }

  // 4. 窗口失焦（blur）
  {
    const { timers, win, state, ctrl } = makeHarness({ initial: 20 });
    ctrl.handlePointerDown(1, { button: 0, pointerId: 1, pointerType: "mouse", clientX: 10, clientY: 10 });
    timers.advanceBy(STEPPER_HOLD_DELAY_MS);
    win.dispatchEvent({ type: "blur" });
    assert.equal(ctrl.isActive(), false);
    timers.advanceBy(1000);
    assert.equal(state.value, 21);
  }

  // 5. 页面隐藏（visibilitychange）
  {
    const { timers, doc, state, ctrl } = makeHarness({ initial: 20 });
    ctrl.handlePointerDown(1, { button: 0, pointerId: 1, pointerType: "mouse", clientX: 10, clientY: 10 });
    timers.advanceBy(STEPPER_HOLD_DELAY_MS);
    doc.hidden = true;
    doc.dispatchEvent({ type: "visibilitychange" });
    assert.equal(ctrl.isActive(), false);
    timers.advanceBy(1000);
    assert.equal(state.value, 21);
  }

  // 6. 到上限自动停止、到下限自动停止
  {
    const { timers, state, ctrl } = makeHarness({ initial: 98, min: 0, max: 100, step: 1 });
    ctrl.handlePointerDown(1, { button: 0, pointerId: 1, pointerType: "mouse", clientX: 10, clientY: 10 });
    timers.advanceBy(STEPPER_HOLD_DELAY_MS + STEPPER_REPEAT_START_MS);
    assert.equal(state.value, 100);
    assert.equal(ctrl.isActive(), false, "到上限后必须立刻停止连发");
    assert.equal(timers.pendingCount(), 0);
  }
  {
    const { timers, state, ctrl } = makeHarness({ initial: 2, min: 0, max: 100, step: 1 });
    ctrl.handlePointerDown(-1, { button: 0, pointerId: 1, pointerType: "mouse", clientX: 10, clientY: 10 });
    timers.advanceBy(STEPPER_HOLD_DELAY_MS + STEPPER_REPEAT_START_MS);
    assert.equal(state.value, 0);
    assert.equal(ctrl.isActive(), false, "到下限后必须立刻停止连发");
    assert.equal(timers.pendingCount(), 0);
  }

  // 7. 变禁用立即停止
  {
    const { timers, state, ctrl } = makeHarness({ initial: 20 });
    ctrl.handlePointerDown(1, { button: 0, pointerId: 1, pointerType: "mouse", clientX: 10, clientY: 10 });
    timers.advanceBy(STEPPER_HOLD_DELAY_MS);
    state.disabled = true;
    ctrl.syncAvailability();
    assert.equal(ctrl.isActive(), false);
    timers.advanceBy(1000);
    assert.equal(state.value, 21);
  }

  // 8. 组件卸载（destroy）立即停止并清理全部全局监听
  {
    const { timers, win, doc, state, ctrl } = makeHarness({ initial: 20 });
    ctrl.handlePointerDown(1, { button: 0, pointerId: 1, pointerType: "mouse", clientX: 10, clientY: 10 });
    assert.ok(win.listenerCount("blur") > 0);
    assert.ok(doc.listenerCount("visibilitychange") > 0);
    ctrl.destroy();
    assert.equal(ctrl.isActive(), false);
    assert.equal(timers.pendingCount(), 0);
    assert.equal(win.listenerCount("blur"), 0);
    assert.equal(doc.listenerCount("visibilitychange"), 0);
    timers.advanceBy(1000);
    assert.equal(state.value, 20);
  }

  // 9. 按下急停（estopBus）立刻停止，且随后松手 click 不再多加
  {
    const { timers, win, state, ctrl } = makeHarness({ initial: 20 });
    ctrl.handlePointerDown(1, { button: 0, pointerId: 1, pointerType: "mouse", clientX: 10, clientY: 10 });
    timers.advanceBy(STEPPER_HOLD_DELAY_MS);
    assert.equal(state.value, 21);
    announceEstopPressed(win);
    assert.equal(ctrl.isActive(), false, "按下急停必须立刻停下步进器连发");
    assert.equal(timers.pendingCount(), 0);
    timers.advanceBy(1000);
    ctrl.handleClick(1, { detail: 1 });
    assert.equal(state.value, 21, "急停中断长按后松手 click 不得多加");
  }
});

test("stepperLongestDisplayText 按边界与小数步长推算最长占位文本", async () => {
  const server = await getViteSsrServer();
  const { stepperLongestDisplayText } = await server.ssrLoadModule("/src/ui/controls/Inputs.jsx");

  assert.equal(
    stepperLongestDisplayText({ value: 1800, min: 100, max: 6000, step: 50, unit: "mm/min" }),
    "6000 mm/min",
  );
  assert.equal(
    stepperLongestDisplayText({ value: 3, min: 0.1, max: 30, step: 0.5, unit: "mm" }),
    "29.5 mm",
    "小数步长应考虑 max - step（如 29.5 mm 比 30 mm 更长）",
  );
  assert.equal(
    stepperLongestDisplayText({ value: 0.1, min: 0.02, max: 1, step: 0.01, unit: "mm" }),
    "0.99 mm",
  );
  assert.equal(
    stepperLongestDisplayText({ value: 42, min: 1, max: 100, step: 1, formatValue: (v) => `${v}%` }),
    "100%",
  );
});
