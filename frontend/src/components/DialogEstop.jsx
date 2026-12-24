import React, { useLayoutEffect, useState } from "react";
import { createPortal } from "react-dom";
import { OctagonAlert } from "lucide-react";

const PROXY_ID = "app-dialog-estop";
const EDGE_INSET = 8;
/** 弹窗内容让到急停下边缘之后再留这么多空隙 */
const SAFE_GAP = 8;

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
  document.documentElement.style.setProperty("--estop-safe-top", `${Math.ceil(rect.bottom) + SAFE_GAP}px`);
  if (isReachable(button, rect)) return null;
  // 发送进度浮层自带急停；它自己露着时不再补第二个
  const overlayEstop = document.getElementById("send-estop");
  if (overlayEstop && isReachable(overlayEstop, overlayEstop.getBoundingClientRect())) return null;
  return {
    left: rect.left,
    top: rect.top,
    width: rect.width,
    height: rect.height,
    borderRadius: window.getComputedStyle(button).borderRadius,
  };
}

/**
 * 全站唯一的急停补位（2026-12-24）：顶栏急停只要被任何弹窗、抽屉或浮层盖住，就在最上层原位补一个。
 * 按“点不点得到”判断，不认弹窗的类名，新弹窗不用接入也不会漏。
 * 点击转发给顶栏急停本身，不另写停机逻辑；等待确认的弹窗由顶栏急停的广播收起（见 estopBus.js）。
 */
export function DialogEstop() {
  const [box, setBox] = useState(null);
  useLayoutEffect(() => {
    let frame = 0;
    const update = () => {
      frame = 0;
      const next = measure();
      setBox((prev) =>
        prev && next && Object.keys(next).every((key) => prev[key] === next[key]) ? prev : next);
    };
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(update);
    };
    update();
    // 弹窗都挂在 body 上：挂上的同一刻就补位，不留一帧按不到急停的空档；页面内部的变化合并到下一帧
    const mutations = new MutationObserver((records) => {
      if (records.some((record) => record.target === document.body && record.type === "childList")) update();
      else schedule();
    });
    mutations.observe(document.body, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["class", "hidden", "aria-hidden", "open"],
    });
    // 顶栏换行、侧栏收起都会挪动急停
    const sizes = new ResizeObserver(schedule);
    for (const el of document.querySelectorAll(".ob-top, .ob-side, #nav-estop")) sizes.observe(el);
    window.addEventListener("resize", schedule);
    window.addEventListener("scroll", schedule, { capture: true, passive: true });
    document.addEventListener("transitionend", schedule, true);
    document.addEventListener("animationend", schedule, true);
    return () => {
      cancelAnimationFrame(frame);
      mutations.disconnect();
      sizes.disconnect();
      window.removeEventListener("resize", schedule);
      window.removeEventListener("scroll", schedule, true);
      document.removeEventListener("transitionend", schedule, true);
      document.removeEventListener("animationend", schedule, true);
      document.documentElement.style.removeProperty("--estop-safe-top");
    };
  }, []);

  if (!box) return null;
  return createPortal(
    <button
      type="button"
      className="ob-estop app-dialog-estop"
      id={PROXY_ID}
      tabIndex={-1}
      style={box}
      // 不抢弹窗里的焦点，回车仍归弹窗处理
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => document.getElementById("nav-estop").click()}
      title="急停 0x18（与顶栏急停为同一动作）；不能替代控制器硬件急停"
    >
      <OctagonAlert size={16} aria-hidden="true" />
      <span>急停 0x18</span>
    </button>,
    document.body,
  );
}
