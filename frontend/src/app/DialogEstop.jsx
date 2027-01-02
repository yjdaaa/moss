import React, { useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { OctagonAlert } from "lucide-react";
import { installEstopTouch } from "../shared/job/estopTouch.js";

const PROXY_ID = "app-dialog-estop";
const EDGE_INSET = 8;
/** 弹窗内容让到急停下边缘之后再留这么多空隙 */
const SAFE_GAP = 8;
/** 松手到 click 之间最多等这么久：触屏的 mousedown / click 在手指离开之后才补发 */
const CLICK_GRACE_MS = 400;
/** 动画会每帧改 style：这类变化两次重算至少隔这么久，头一次与停下来那次都不漏 */
const STYLE_GAP_MS = 100;

/** 按钮中心与四角是否都能直接点到（不算补位按钮自己）。 */
function isReachable(button, rect) {
  const xs = [rect.left + EDGE_INSET, rect.right - EDGE_INSET];
  const ys = [rect.top + EDGE_INSET, rect.bottom - EDGE_INSET];
  const points = [[rect.left + rect.width / 2, rect.top + rect.height / 2], ...xs.flatMap((x) => ys.map((y) => [x, y]))];
  return points.every(([x, y]) => {
    const top = document.elementsFromPoint(x, y).find((el) => !el.closest(`#${PROXY_ID}`));
    return Boolean(top) && button.contains(top);
  });
}

function measure() {
  const button = document.getElementById("nav-estop");
  const rect = button?.getBoundingClientRect();
  // 没有顶栏（配对页、单组件夹具）
  if (!rect?.width || !rect.height) return null;
  const topBarRect = document.querySelector(".m-top")?.getBoundingClientRect();
  const phoneStatusRect = document.querySelector(".m-phone-status")?.getBoundingClientRect();
  const estopSafeTop = Math.ceil(rect.bottom) + SAFE_GAP;
  const navBarBottom = topBarRect?.height ? Math.ceil(topBarRect.bottom) + 4 : estopSafeTop;
  const statusBottom = phoneStatusRect?.height ? Math.ceil(phoneStatusRect.bottom) + 4 : estopSafeTop;
  const emergencyTop = Math.max(estopSafeTop, navBarBottom, statusBottom);
  document.documentElement.style.setProperty("--m-nav-estop-safe-top", `${emergencyTop}px`);

  // 全站唯一紧急红条可见时，把所有弹窗的 --estop-safe-top 统一推到红条主条下方，确保弹窗内容避让红条
  const emergencyHead = document.getElementById("emergency-alert-bar-head");
  const emgRect = emergencyHead?.getBoundingClientRect();
  const safeTop = emgRect?.height > 0
    ? Math.max(estopSafeTop, Math.ceil(emgRect.bottom) + SAFE_GAP)
    : estopSafeTop;
  document.documentElement.style.setProperty("--estop-safe-top", `${safeTop}px`);
  // 发送面板沿用自己的急停回调，在顶栏原位显示，保持触屏与键盘只有一个可点入口。
  const overlayEstop = document.getElementById("send-estop");
  if (overlayEstop) {
    const style = overlayEstop.style;
    for (const key of ["left", "top", "width", "height"]) {
      const value = `${rect[key]}px`;
      if (style[key] !== value) style[key] = value;
    }
  }
  if (isReachable(button, rect)) return null;
  if (overlayEstop && isReachable(overlayEstop, overlayEstop.getBoundingClientRect())) return null;
  return {
    left: rect.left,
    top: rect.top,
    width: rect.width,
    height: rect.height,
    borderRadius: window.getComputedStyle(button).borderRadius,
    isNewUi: button.classList.contains("m-estop"),
    label: button.textContent?.trim() || "急停 0x18",
  };
}

/**
 * 全站唯一的急停补位（2026-12-24）：顶栏急停只要被任何弹窗、抽屉或浮层盖住，就在最上层原位补一个。
 * 按“点不点得到”判断，不认弹窗的类名，新弹窗不用接入也不会漏。
 * 点击转发给顶栏急停本身，不另写停机逻辑；等待确认的弹窗由顶栏急停的广播收起（见 estopBus.js）。
 */
export function DialogEstop() {
  const [box, setBox] = useState(null);
  const clickRef = useRef(null);
  useLayoutEffect(() => {
    let frame = 0;
    let styleTimer = 0;
    let lastUpdate = -Infinity;
    // 按下补位按钮到松手期间钉住它：下拉菜单按下就收起，按钮跟着消失的话这一下就按空了
    // 只认按下补位按钮的那根手指，另一根手指碰哪里都不影响它
    let held = null;
    let releaseTimer = 0;
    const update = () => {
      frame = 0;
      if (held !== null) return;
      lastUpdate = performance.now();
      const next = measure();
      setBox((prev) =>
        prev && next && Object.keys(next).every((key) => prev[key] === next[key]) ? prev : next);
    };
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(update);
    };
    const scheduleForStyle = () => {
      if (frame || styleTimer) return;
      const wait = lastUpdate + STYLE_GAP_MS - performance.now();
      if (wait <= 0) return schedule();
      styleTimer = setTimeout(() => {
        styleTimer = 0;
        schedule();
      }, wait);
    };
    const release = () => {
      clearTimeout(releaseTimer);
      releaseTimer = 0;
      held = null;
      schedule();
    };
    clickRef.current = () => {
      document.getElementById("nav-estop").click();
      release();
    };
    const press = (event) => {
      const onProxy = Boolean(event.target?.closest?.(`#${PROXY_ID}`));
      if (onProxy && (held === null || releaseTimer)) {
        clearTimeout(releaseTimer);
        releaseTimer = 0;
        held = event.pointerId;
      } else if (!onProxy && (held === null || held === event.pointerId)) {
        release();
      }
    };
    const lift = (event) => {
      if (event.pointerId !== held) return;
      clearTimeout(releaseTimer);
      releaseTimer = setTimeout(release, CLICK_GRACE_MS);
    };
    const cancel = (event) => {
      if (event.pointerId === held) release();
    };
    // 捕获阶段最先登记：必须赶在“按下即关闭”的浮层收起之前钉住
    const uninstallTouch = installEstopTouch();
    window.addEventListener("pointerdown", press, true);
    window.addEventListener("pointerup", lift, true);
    window.addEventListener("pointercancel", cancel, true);
    window.addEventListener("blur", release);
    update();
    // 弹窗都挂在 body 上：挂上的同一刻就补位，不留一帧按不到急停的空档；页面内部的变化合并到下一帧
    const mutations = new MutationObserver((records) => {
      if (records.some((record) => record.target === document.body && record.type === "childList")) update();
      else if (records.some((record) => record.attributeName !== "style")) schedule();
      else scheduleForStyle();
    });
    mutations.observe(document.body, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["class", "hidden", "aria-hidden", "open", "style"],
    });
    // 顶栏换行、侧栏收起都会挪动急停
    const sizes = new ResizeObserver(schedule);
    for (const el of document.querySelectorAll(".m-top, .m-phone-status, [data-estop-anchor], #nav-estop")) sizes.observe(el);
    window.addEventListener("resize", schedule);
    window.addEventListener("scroll", schedule, { capture: true, passive: true });
    window.addEventListener("moss:emergency-bar-layout", schedule);
    document.addEventListener("transitionend", schedule, true);
    document.addEventListener("animationend", schedule, true);
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(styleTimer);
      clearTimeout(releaseTimer);
      uninstallTouch();
      window.removeEventListener("pointerdown", press, true);
      window.removeEventListener("pointerup", lift, true);
      window.removeEventListener("pointercancel", cancel, true);
      window.removeEventListener("blur", release);
      mutations.disconnect();
      sizes.disconnect();
      window.removeEventListener("resize", schedule);
      window.removeEventListener("scroll", schedule, true);
      window.removeEventListener("moss:emergency-bar-layout", schedule);
      document.removeEventListener("transitionend", schedule, true);
      document.removeEventListener("animationend", schedule, true);
      document.documentElement.style.removeProperty("--estop-safe-top");
      document.documentElement.style.removeProperty("--m-nav-estop-safe-top");
    };
  }, []);

  if (!box) return null;
  const { isNewUi: _isNewUi, label, ...boxStyle } = box;
  return createPortal(
    <button
      type="button"
      className="m-ui m-estop m-dialog-estop"
      id={PROXY_ID}
      data-estop="true"
      tabIndex={-1}
      style={boxStyle}
      // 不抢弹窗里的焦点，回车仍归弹窗处理
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => clickRef.current()}
      title="急停 0x18（与顶栏急停为同一动作）；不能替代控制器硬件急停"
    >
      <OctagonAlert size={16} aria-hidden="true" />
      <span>{label}</span>
    </button>,
    document.body,
  );
}
