import { useEffect, useLayoutEffect, useRef } from "react";
import { SPRING_PRESETS, createSpring } from "./spring.js";

const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

/**
 * 纯函数：计算选中项相对容器内容左上角的本地 CSS 几何矩形。
 * 通过 `getBoundingClientRect().width / offsetWidth` 自动抵消祖先 transform scale（如弹层进场动画），
 * 同时加上 `scrollLeft / scrollTop` 支持横向滚动的选项栏。
 */
export function measureIndicatorBox(container, activeEl) {
  if (!container || !activeEl) return null;
  const cRect = container.getBoundingClientRect?.();
  const iRect = activeEl.getBoundingClientRect?.();
  if (!cRect || !iRect || iRect.width <= 0 || iRect.height <= 0) return null;
  const scaleX = container.offsetWidth > 0 ? cRect.width / container.offsetWidth : 1;
  const scaleY = container.offsetHeight > 0 ? cRect.height / container.offsetHeight : 1;
  const sx = scaleX > 0.01 ? scaleX : 1;
  const sy = scaleY > 0.01 ? scaleY : 1;
  return {
    x: (iRect.left - cRect.left) / sx - (container.clientLeft || 0) + (container.scrollLeft || 0),
    y: (iRect.top - cRect.top) / sy - (container.clientTop || 0) + (container.scrollTop || 0),
    w: iRect.width / sx,
    h: iRect.height / sy,
  };
}

/**
 * Segmented 与桌面顶栏五页签（.m-ftabs）共用的选中块滑动钩子：
 * - 首次出现、尺寸变化、动态增删选项时直接到位，不滑；
 * - 只有切换选中项时通过弹簧平滑滑动（支持多行 X/Y/W/H 四维联动，连点中途改向不跳）；
 * - 无选中项或不可见时自动隐藏，并撤回 data-sliding-ready；
 * - 脚本未运行（SSR / 首帧前）不标 data-sliding-ready，样式回退原选中底色。
 */
export function useSlidingIndicator({
  activeKey = null,
  getActiveElement,
  layoutSignature = "",
} = {}) {
  const containerRef = useRef(null);
  const indicatorRef = useRef(null);
  const getActiveRef = useRef(getActiveElement);
  getActiveRef.current = getActiveElement;
  const activeKeyRef = useRef(activeKey);
  activeKeyRef.current = activeKey;

  const prevKeyRef = useRef(null);
  const springsRef = useRef(null);
  const stateRef = useRef({ x: 0, y: 0, w: 0, h: 0 });

  const paint = () => {
    const ind = indicatorRef.current;
    if (!ind) return;
    const { x, y, w, h } = stateRef.current;
    ind.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    ind.style.width = `${Math.max(0, w)}px`;
    ind.style.height = `${Math.max(0, h)}px`;
  };

  const ensureSprings = () => {
    if (springsRef.current) return springsRef.current;
    const make = (field) =>
      createSpring({
        initial: 0,
        eps: 0.05,
        onUpdate: (v) => {
          stateRef.current[field] = v;
          paint();
        },
      });
    springsRef.current = {
      x: make("x"),
      y: make("y"),
      w: make("w"),
      h: make("h"),
    };
    return springsRef.current;
  };

  const hide = () => {
    const container = containerRef.current;
    const springs = springsRef.current;
    if (springs) {
      springs.x.stop();
      springs.y.stop();
      springs.w.stop();
      springs.h.stop();
    }
    if (container) {
      container.removeAttribute("data-sliding-ready");
    }
    prevKeyRef.current = null;
  };

  const sync = (animate) => {
    const container = containerRef.current;
    const ind = indicatorRef.current;
    const key = activeKeyRef.current;
    if (!container || !ind || key === null || key === undefined) {
      hide();
      return;
    }
    const activeEl = getActiveRef.current?.();
    const box = measureIndicatorBox(container, activeEl);
    if (!box) {
      hide();
      return;
    }

    const springs = ensureSprings();
    const shouldAnimate = Boolean(animate && prevKeyRef.current !== null && prevKeyRef.current !== key);
    prevKeyRef.current = key;
    container.setAttribute("data-sliding-ready", "true");

    if (shouldAnimate) {
      springs.x.go(box.x, SPRING_PRESETS.indicator);
      springs.y.go(box.y, SPRING_PRESETS.indicator);
      springs.w.go(box.w, SPRING_PRESETS.indicatorWidth);
      springs.h.go(box.h, SPRING_PRESETS.indicatorWidth);
    } else {
      springs.x.set(box.x);
      springs.y.set(box.y);
      springs.w.set(box.w);
      springs.h.set(box.h);
      paint();
    }
  };

  // activeKey 变化时按切换滑行；layoutSignature（选项增删/文案变动）变化但 activeKey 未变时直接到位
  useIsomorphicLayoutEffect(() => {
    sync(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeKey, layoutSignature]);

  // 监听容器、各子项尺寸变动、窗口缩放及字体加载完成：一律直接到位不滑
  useEffect(() => {
    const container = containerRef.current;
    if (!container || typeof window === "undefined") return undefined;

    const snap = () => sync(false);
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(snap) : null;
    if (ro) {
      ro.observe(container);
      for (const child of container.children) {
        if (child !== indicatorRef.current) ro.observe(child);
      }
    }
    window.addEventListener("resize", snap);
    let alive = true;
    document.fonts?.ready?.then(() => {
      if (alive) snap();
    }).catch(() => {});

    return () => {
      alive = false;
      ro?.disconnect();
      window.removeEventListener("resize", snap);
    };
    // 选项增删时重新挂 ResizeObserver 到最新子元素集合
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [layoutSignature]);

  // 卸载时销毁弹簧，确保不残留 RAF
  useEffect(() => () => {
    const springs = springsRef.current;
    if (springs) {
      springs.x.destroy();
      springs.y.destroy();
      springs.w.destroy();
      springs.h.destroy();
      springsRef.current = null;
    }
  }, []);

  return { containerRef, indicatorRef };
}
