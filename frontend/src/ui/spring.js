/**
 * 轻量二阶弹簧工具与全站动效预设。
 *
 * 弹簧角频率（ω）与阻尼比（ζ）取值参考 fursonek/smooth 的 smooth-motion（MIT / Apache-2.0），
 * 仅借鉴参数手感，不引入第三方动画库、不搬运源码。
 */

export const SPRING_PRESETS = Object.freeze({
  /** 弹层打开：带轻微弹性回弹。 */
  open: Object.freeze({ omega: 17, zeta: 0.76 }),
  /** 弹层收起：临界阻尼不回弹，约 0.2s 收完。 */
  close: Object.freeze({ omega: 24, zeta: 1 }),
  /** 状态胶囊展开成任务面板：与演示第 5 项一致，柔和弹性。 */
  capsuleOpen: Object.freeze({ omega: 15, zeta: 0.78 }),
  /** 任务面板缩回状态胶囊：临界阻尼不回弹。 */
  capsuleClose: Object.freeze({ omega: 19, zeta: 1 }),
  /** 选中块位移动效：轻快利落，略带弹性。 */
  indicator: Object.freeze({ omega: 22, zeta: 0.82 }),
  /** 选中块宽度动效：更稳，少晃动。 */
  indicatorWidth: Object.freeze({ omega: 22, zeta: 0.9 }),
});

/** 数字滚动单次时长（毫秒）。 */
export const ROLLING_NUMBER_DURATION_MS = 320;

const MAX_DT_SEC = 0.05;
const SUBSTEP_SEC = 0.002;
const DEFAULT_EPS = 0.0008;

/** 判断系统是否启用了“减少动态效果”。 */
export function prefersReducedMotion(win = globalThis.window) {
  try {
    return Boolean(win?.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches);
  } catch {
    return false;
  }
}

/**
 * 纯函数：按 2ms 子步半隐式欧拉法推进弹簧一帧。
 * 返回 `{ value, velocity, settled }`，支持中途随时改目标并延续当前位置与速度。
 */
export function stepSpring(
  value,
  velocity,
  target,
  dtSec,
  { omega = 22, zeta = 0.82, eps = DEFAULT_EPS } = {},
) {
  if (!Number.isFinite(target)) {
    return { value: 0, velocity: 0, settled: true };
  }
  if (!Number.isFinite(value) || !Number.isFinite(velocity) || !Number.isFinite(omega) || omega <= 0) {
    return { value: target, velocity: 0, settled: true };
  }
  const safeZeta = Number.isFinite(zeta) && zeta >= 0 ? zeta : 1;
  const clampedDt = Math.min(MAX_DT_SEC, Math.max(0, Number.isFinite(dtSec) ? dtSec : 0));

  let x = value;
  let v = velocity;
  if (clampedDt > 0) {
    const steps = Math.max(1, Math.ceil(clampedDt / SUBSTEP_SEC));
    const h = clampedDt / steps;
    const w2 = omega * omega;
    const damp = 2 * safeZeta * omega;
    for (let i = 0; i < steps; i += 1) {
      v += (-w2 * (x - target) - damp * v) * h;
      x += v * h;
    }
  }

  const settled = Math.abs(x - target) < eps && Math.abs(v) < eps * 20;
  if (settled) {
    return { value: target, velocity: 0, settled: true };
  }
  return { value: x, velocity: v, settled: false };
}

/**
 * 创建可中途改向的弹簧实例：
 * - 改目标时保留当前位置与速度，绝不跳变；
 * - 命中系统“减少动态效果”时直接到位；
 * - 支持依赖注入时钟与帧调度函数，便于单测确定性验证。
 */
export function createSpring({
  initial = 0,
  initialVelocity = 0,
  eps = DEFAULT_EPS,
  onUpdate = null,
  onSettled = null,
  raf = null,
  caf = null,
  now = null,
  isReducedMotion = null,
} = {}) {
  const scheduleFrame = raf || ((fn) => globalThis.requestAnimationFrame(fn));
  const cancelFrame = caf || ((id) => globalThis.cancelAnimationFrame(id));
  const getNow = now || (() => (globalThis.performance?.now ? globalThis.performance.now() : Date.now()));
  const checkReduced = isReducedMotion || (() => prefersReducedMotion());

  let value = Number.isFinite(initial) ? initial : 0;
  let velocity = Number.isFinite(initialVelocity) ? initialVelocity : 0;
  let target = value;
  let omega = SPRING_PRESETS.indicator.omega;
  let zeta = SPRING_PRESETS.indicator.zeta;
  let frameId = 0;
  let lastTime = 0;
  let destroyed = false;

  const cancel = () => {
    if (frameId) {
      cancelFrame(frameId);
      frameId = 0;
    }
  };

  const tick = (ts) => {
    frameId = 0;
    if (destroyed) return;
    const current = Number.isFinite(ts) ? ts : getNow();
    const dtSec = Math.max(0, (current - lastTime) / 1000);
    lastTime = current;

    const next = stepSpring(value, velocity, target, dtSec, { omega, zeta, eps });
    value = next.value;
    velocity = next.velocity;
    onUpdate?.(value, velocity);

    if (destroyed) return;
    if (next.settled) {
      onSettled?.(value);
    } else {
      frameId = scheduleFrame(tick);
    }
  };

  const set = (nextValue) => {
    if (destroyed || !Number.isFinite(nextValue)) return;
    cancel();
    value = nextValue;
    target = nextValue;
    velocity = 0;
    onUpdate?.(value, 0);
  };

  const go = (nextTarget, preset = SPRING_PRESETS.indicator) => {
    if (destroyed || !Number.isFinite(nextTarget)) return;
    target = nextTarget;
    omega = Number.isFinite(preset?.omega) ? preset.omega : SPRING_PRESETS.indicator.omega;
    zeta = Number.isFinite(preset?.zeta) ? preset.zeta : SPRING_PRESETS.indicator.zeta;

    if (checkReduced()) {
      cancel();
      value = target;
      velocity = 0;
      onUpdate?.(value, 0);
      if (!destroyed) onSettled?.(value);
      return;
    }

    if (Math.abs(value - target) < eps && Math.abs(velocity) < eps * 20) {
      cancel();
      value = target;
      velocity = 0;
      onUpdate?.(value, 0);
      if (!destroyed) onSettled?.(value);
      return;
    }

    if (!frameId) {
      lastTime = getNow();
      frameId = scheduleFrame(tick);
    }
  };

  const stop = () => {
    cancel();
    velocity = 0;
  };

  const destroy = () => {
    destroyed = true;
    cancel();
    velocity = 0;
  };

  return {
    go,
    set,
    stop,
    destroy,
    getValue: () => value,
    getVelocity: () => velocity,
    getTarget: () => target,
    isRunning: () => Boolean(frameId),
  };
}
