import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { SPRING_PRESETS, createSpring, prefersReducedMotion } from "./spring.js";
import {
  computeCapsuleDockLayout,
  computeCapsuleMorphFrame,
  measureEmergencyBarHeadRect,
  measureNavEstopRect,
  measureOriginCapsule,
} from "./capsuleMorph.js";
import { takeActiveCapsuleGhost } from "./overlayGhost.js";

const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

/** 展开弹簧（15/0.78）最长兜底时间：确保任何后台节流或内容变化都不会卡在半截。 */
const MAX_OPEN_MORPH_MS = 650;

function readPanelRadius(panelEl, win) {
  const raw = Number.parseFloat(win?.getComputedStyle?.(panelEl)?.borderTopLeftRadius);
  return Number.isFinite(raw) && raw > 0 ? raw : 22;
}

/**
 * 为带 `originSelector` 的 `Sheet` 提供状态胶囊停靠布局、弹性展开（15/0.78）、
 * 窗口缩放/尺寸变更同步以及半途收起/再打开的无缝接力快照。
 */
export function useCapsuleSheet({
  backdropRef,
  panelRef,
  innerRef,
  originSelector = "",
  active = true,
  size = "np",
}) {
  const sizeRef = useRef(size);
  sizeRef.current = size;
  const activeRef = useRef(active);
  activeRef.current = active;

  const isCapsuleActiveRef = useRef(false);
  const springRef = useRef(null);
  const fallbackTimerRef = useRef(0);
  const morphRef = useRef(null);
  const pressedWhileOpeningRef = useRef(false);

  const stopSpring = useCallback(() => {
    if (fallbackTimerRef.current) {
      window.clearTimeout(fallbackTimerRef.current);
      fallbackTimerRef.current = 0;
    }
    if (springRef.current) {
      springRef.current.destroy();
      springRef.current = null;
    }
  }, []);

  const clearMorphInline = useCallback(() => {
    const backdrop = backdropRef.current;
    const panel = panelRef.current;
    const inner = innerRef.current;
    if (backdrop) {
      backdrop.style.removeProperty("--m-cap-scrim-a");
    }
    if (panel) {
      panel.classList.remove("is-capsule-morphing");
      panel.style.left = "";
      panel.style.top = "";
      panel.style.width = "";
      panel.style.height = "";
      panel.style.borderRadius = "";
    }
    if (inner) {
      inner.style.width = "";
      inner.style.height = "";
      inner.style.left = "";
      inner.style.transform = "";
      inner.style.opacity = "";
    }
    morphRef.current = null;
  }, [backdropRef, panelRef, innerRef]);

  const clearDock = useCallback(() => {
    stopSpring();
    clearMorphInline();
    isCapsuleActiveRef.current = false;
    const backdrop = backdropRef.current;
    const panel = panelRef.current;
    if (backdrop) {
      backdrop.classList.remove("m-scrim-capsule");
    }
    if (panel) {
      panel.classList.remove("m-sheet-capsule", "m-sheet-capsule-phone");
      panel.style.removeProperty("--m-cap-top");
      panel.style.removeProperty("--m-cap-left");
      panel.style.removeProperty("--m-cap-right");
      panel.style.removeProperty("--m-cap-w");
      panel.style.removeProperty("--m-cap-max-h");
    }
  }, [backdropRef, panelRef, stopSpring, clearMorphInline]);

  const applyDockLayout = useCallback((layout) => {
    const backdrop = backdropRef.current;
    const panel = panelRef.current;
    if (!backdrop || !panel) return;
    backdrop.classList.add("m-scrim-capsule");
    panel.classList.add("m-sheet-capsule");
    panel.classList.toggle("m-sheet-capsule-phone", layout.mode === "phone");
    panel.style.setProperty("--m-cap-top", `${layout.top}px`);
    panel.style.setProperty("--m-cap-left", `${layout.left}px`);
    panel.style.setProperty("--m-cap-right", `${layout.right}px`);
    panel.style.setProperty("--m-cap-w", `${layout.width}px`);
    panel.style.setProperty("--m-cap-max-h", `${layout.maxHeight}px`);
    isCapsuleActiveRef.current = true;
  }, [backdropRef, panelRef]);

  const paintMorphFrame = useCallback((ctx, v, velocity) => {
    const backdrop = backdropRef.current;
    const panel = panelRef.current;
    const inner = innerRef.current;
    if (!backdrop || !panel || !inner) return;
    const estopRect = measureNavEstopRect(document);
    const frame = computeCapsuleMorphFrame({
      from: ctx.originRect,
      to: ctx.targetRect,
      v,
      viewport: { width: window.innerWidth, height: window.innerHeight },
      estopRect,
      closing: false,
      offset: ctx.offset,
    });
    panel.classList.add("is-capsule-morphing");
    backdrop.style.setProperty("--m-cap-scrim-a", String(frame.scrimOpacity));
    panel.style.left = `${frame.left}px`;
    panel.style.top = `${frame.top}px`;
    panel.style.width = `${frame.width}px`;
    panel.style.height = `${frame.height}px`;
    panel.style.borderRadius = `${frame.radius}px`;
    inner.style.width = `${ctx.targetRect.width}px`;
    inner.style.height = `${ctx.targetRect.height}px`;
    inner.style.left = `${frame.contentOffsetX}px`;
    inner.style.transform = `scale(${frame.contentScale})`;
    inner.style.opacity = String(frame.contentOpacity);
    ctx.v = v;
    ctx.velocity = velocity;
    ctx.currentRect = { left: frame.left, top: frame.top, width: frame.width, height: frame.height };
    ctx.currentRadius = frame.radius;
  }, [backdropRef, panelRef, innerRef]);

  const measureCurrentDock = useCallback((overrideSize) => {
    const panel = panelRef.current;
    if (!originSelector || !panel || typeof document === "undefined" || typeof window === "undefined") {
      return null;
    }
    const origin = measureOriginCapsule(originSelector, document, window);
    if (!origin) return null;
    const isPhone = document.documentElement.classList.contains("is-phone");
    const isPhoneLandscape = document.documentElement.classList.contains("is-phone-landscape");
    const isTablet = document.documentElement.classList.contains("is-tablet");
    const estopRect = measureNavEstopRect(document);
    const emergencyRect = measureEmergencyBarHeadRect(document);
    const panelRadius = readPanelRadius(panel, window);
    const layout = computeCapsuleDockLayout({
      originRect: origin.rect,
      estopRect,
      emergencyRect,
      viewport: { width: window.innerWidth, height: window.innerHeight },
      isPhone,
      isPhoneLandscape,
      isTablet,
      size: overrideSize ?? sizeRef.current,
      panelRadius,
    });
    if (!layout) return null;
    return { origin, layout };
  }, [originSelector, panelRef]);

  const measureNaturalTargetRect = useCallback((layout) => {
    const panel = panelRef.current;
    if (!panel) return null;
    const wasMorphing = panel.classList.contains("is-capsule-morphing");
    if (wasMorphing) {
      panel.classList.remove("is-capsule-morphing");
      panel.style.left = "";
      panel.style.top = "";
      panel.style.width = "";
      panel.style.height = "";
      panel.style.borderRadius = "";
    }
    applyDockLayout(layout);
    const r = panel.getBoundingClientRect();
    const radius = readPanelRadius(panel, window);
    return {
      left: r.left,
      top: r.top,
      width: r.width || layout.width,
      height: Math.max(48, Math.min(r.height || layout.maxHeight, layout.maxHeight)),
      radius,
    };
  }, [applyDockLayout, panelRef]);

  // 首次挂载：测量胶囊起点与面板终态，承接可能正在缩回的同源影子，启动 15/0.78 弹簧展开
  useIsomorphicLayoutEffect(() => {
    if (!originSelector || typeof window === "undefined") {
      clearDock();
      return undefined;
    }
    const measured = measureCurrentDock(sizeRef.current);
    if (!measured) {
      clearDock();
      return undefined;
    }
    const targetRect = measureNaturalTargetRect(measured.layout);
    if (!targetRect) {
      clearDock();
      return undefined;
    }

    const handoff = takeActiveCapsuleGhost(originSelector);
    const skipAnim = !activeRef.current || document.hidden || prefersReducedMotion(window);
    if (skipAnim) {
      clearMorphInline();
      return () => {
        stopSpring();
      };
    }

    const startV = handoff && Number.isFinite(handoff.v) ? handoff.v : 0;
    const startVel = handoff && Number.isFinite(handoff.velocity) ? handoff.velocity : 0;
    let offset = null;
    if (handoff?.currentRect) {
      const baseFrame = computeCapsuleMorphFrame({
        from: measured.origin.rect,
        to: targetRect,
        v: startV,
        viewport: { width: window.innerWidth, height: window.innerHeight },
        estopRect: measureNavEstopRect(document),
      });
      const dx = handoff.currentRect.left - baseFrame.left;
      const dy = handoff.currentRect.top - baseFrame.top;
      const dw = handoff.currentRect.width - baseFrame.width;
      const dh = handoff.currentRect.height - baseFrame.height;
      if (Math.abs(dx) > 0.5 || Math.abs(dy) > 0.5 || Math.abs(dw) > 0.5 || Math.abs(dh) > 0.5) {
        offset = { dx, dy, dw, dh, baseV: startV, span: Math.max(0.2, 1 - startV) };
      }
    }

    const ctx = {
      originSelector,
      originRect: measured.origin.rect,
      targetRect,
      v: startV,
      velocity: startVel,
      currentRect: handoff?.currentRect || measured.origin.rect,
      currentRadius: handoff?.currentRadius ?? measured.origin.rect.radius,
      offset,
    };
    morphRef.current = ctx;

    const finishOpen = () => {
      stopSpring();
      clearMorphInline();
    };

    paintMorphFrame(ctx, startV, startVel);

    const spring = createSpring({
      initial: startV,
      initialVelocity: startVel,
      eps: 0.004,
      onUpdate: (v, vel) => {
        if (morphRef.current !== ctx) return;
        paintMorphFrame(ctx, v, vel);
      },
      onSettled: () => {
        if (morphRef.current === ctx) finishOpen();
      },
    });
    springRef.current = spring;
    const runOpen = () => {
      window.clearTimeout(fallbackTimerRef.current);
      fallbackTimerRef.current = window.setTimeout(() => {
        if (morphRef.current === ctx) finishOpen();
      }, MAX_OPEN_MORPH_MS);
      spring.go(1, SPRING_PRESETS.capsuleOpen);
    };
    runOpen();

    // 【安全】展开动画中只要用户按下按钮，立即暂停展开防止按钮从指尖滑跑导致点空；松手后继续走完剩余展开
    // 按到空白或背景时，多半是冲着按钮的最终位置去的：立刻到位，并且这一下不算“点背景关闭”
    const backdrop = backdropRef.current;
    let pausedForPointer = null;
    const resumeAfterPointer = () => {
      if (pausedForPointer === null) return;
      pausedForPointer = null;
      window.removeEventListener("pointerup", onWinPointerRelease, true);
      window.removeEventListener("pointercancel", onWinPointerRelease, true);
      window.removeEventListener("blur", resumeAfterPointer);
      if (morphRef.current === ctx && springRef.current === spring) {
        runOpen();
      }
    };
    const onWinPointerRelease = (event) => {
      if (pausedForPointer === null || event.pointerId === pausedForPointer) {
        // 等紧随其后的 click 在稳定位置完成再恢复展开
        window.setTimeout(resumeAfterPointer, 0);
      }
    };
    const onPointerDown = (event) => {
      pressedWhileOpeningRef.current = false;
      if (morphRef.current !== ctx || !springRef.current) return;
      if (!event.target?.closest?.('button, [role="button"], a, input, select, textarea, summary')) {
        pressedWhileOpeningRef.current = true;
        finishOpen();
        return;
      }
      pausedForPointer = event.pointerId;
      spring.stop();
      // 兜底计时一并暂停，否则按住稍久面板会突然到位，按钮从指尖滑走
      window.clearTimeout(fallbackTimerRef.current);
      window.addEventListener("pointerup", onWinPointerRelease, true);
      window.addEventListener("pointercancel", onWinPointerRelease, true);
      window.addEventListener("blur", resumeAfterPointer);
    };
    backdrop?.addEventListener("pointerdown", onPointerDown, true);

    return () => {
      backdrop?.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("pointerup", onWinPointerRelease, true);
      window.removeEventListener("pointercancel", onWinPointerRelease, true);
      window.removeEventListener("blur", resumeAfterPointer);
      stopSpring();
    };
  }, [originSelector, active, clearDock, clearMorphInline, measureCurrentDock, measureNaturalTargetRect, paintMorphFrame, backdropRef, stopSpring]);

  // 尺寸档位（单任务 np <-> 双任务 md）或窗口/胶囊几何变化时实时重排，动画中亦不卡半截
  const resyncLayout = useCallback(() => {
    if (!originSelector || typeof window === "undefined") return;
    const measured = measureCurrentDock(sizeRef.current);
    if (!measured) {
      clearDock();
      return;
    }
    const ctx = morphRef.current;
    if (ctx && springRef.current) {
      const prevRect = ctx.currentRect;
      const nextTarget = measureNaturalTargetRect(measured.layout);
      if (!nextTarget) {
        clearDock();
        return;
      }
      ctx.originRect = measured.origin.rect;
      ctx.targetRect = nextTarget;
      const baseFrame = computeCapsuleMorphFrame({
        from: ctx.originRect,
        to: nextTarget,
        v: ctx.v,
        viewport: { width: window.innerWidth, height: window.innerHeight },
        estopRect: measureNavEstopRect(document),
      });
      ctx.offset = {
        dx: prevRect.left - baseFrame.left,
        dy: prevRect.top - baseFrame.top,
        dw: prevRect.width - baseFrame.width,
        dh: prevRect.height - baseFrame.height,
        baseV: ctx.v,
        span: Math.max(0.2, 1 - ctx.v),
      };
      paintMorphFrame(ctx, ctx.v, ctx.velocity);
    } else {
      applyDockLayout(measured.layout);
    }
  }, [originSelector, measureCurrentDock, clearDock, measureNaturalTargetRect, paintMorphFrame, applyDockLayout]);

  const prevSizeRef = useRef(size);
  useIsomorphicLayoutEffect(() => {
    if (!originSelector) return;
    if (prevSizeRef.current === size) return;
    prevSizeRef.current = size;
    resyncLayout();
  }, [originSelector, size, resyncLayout]);

  useEffect(() => {
    if (!originSelector || typeof window === "undefined") return undefined;
    let rafId = 0;
    const schedule = () => {
      if (rafId) return;
      rafId = window.requestAnimationFrame(() => {
        rafId = 0;
        resyncLayout();
      });
    };
    window.addEventListener("resize", schedule);
    window.addEventListener("moss:emergency-bar-layout", schedule);
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(schedule) : null;
    if (ro) {
      const originEl = document.querySelector(originSelector);
      const estopEl = document.getElementById("nav-estop");
      if (originEl) ro.observe(originEl);
      if (estopEl) ro.observe(estopEl);
    }
    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      window.removeEventListener("resize", schedule);
      window.removeEventListener("moss:emergency-bar-layout", schedule);
      ro?.disconnect();
    };
  }, [originSelector, resyncLayout]);

  const getCapsuleSnapshot = useCallback(() => {
    if (!originSelector || !isCapsuleActiveRef.current) return null;
    const activeMorph = morphRef.current;
    stopSpring();
    if (activeMorph) {
      return {
        originSelector,
        originRect: activeMorph.originRect,
        targetRect: activeMorph.targetRect,
        currentRect: activeMorph.currentRect,
        currentRadius: activeMorph.currentRadius,
        v: activeMorph.v,
        velocity: activeMorph.velocity,
      };
    }
    const origin = measureOriginCapsule(originSelector, document, window);
    if (!origin) return null;
    const panel = panelRef.current;
    const rect = panel?.getBoundingClientRect?.();
    if (!rect || rect.width <= 0 || rect.height <= 0) return null;
    const radius = readPanelRadius(panel, window);
    return {
      originSelector,
      originRect: origin.rect,
      targetRect: { left: rect.left, top: rect.top, width: rect.width, height: rect.height, radius },
      currentRect: { left: rect.left, top: rect.top, width: rect.width, height: rect.height },
      currentRadius: radius,
      v: 1,
      velocity: 0,
    };
  }, [originSelector, panelRef, stopSpring]);

  return { getCapsuleSnapshot, pressedWhileOpeningRef };
}
