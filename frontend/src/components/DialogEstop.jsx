import React, { useLayoutEffect, useState } from "react";
import { OctagonAlert } from "lucide-react";

/** 顶栏急停当前在视口里的位置；没有顶栏（配对页、单组件夹具）时返回 null。 */
function measureEstop() {
  const button = document.getElementById("nav-estop");
  const rect = button?.getBoundingClientRect();
  if (!rect?.width || !rect.height) return null;
  return {
    left: rect.left,
    top: rect.top,
    width: rect.width,
    height: rect.height,
    borderRadius: window.getComputedStyle(button).borderRadius,
  };
}

/**
 * 全局对话框打开时的急停：遮罩盖住整页（含顶栏），所以在遮罩之上原位补一个急停按钮，其余控件仍被遮罩隔离。
 * 点击直接触发顶栏急停本身，不另写一套停机逻辑。按下时不抢对话框里的焦点，回车仍归对话框处理。
 */
export function DialogEstop({ onTriggered }) {
  const [box, setBox] = useState(null);
  useLayoutEffect(() => {
    const measure = () => {
      setBox((prev) => {
        const next = measureEstop();
        return prev && next && Object.keys(next).every((key) => prev[key] === next[key]) ? prev : next;
      });
    };
    measure();
    window.addEventListener("resize", measure);
    window.addEventListener("scroll", measure, { capture: true, passive: true });
    // 顶栏换行、侧栏收起都会挪动急停
    const observer = new ResizeObserver(measure);
    for (const el of document.querySelectorAll(".ob-top, .ob-side, #nav-estop")) observer.observe(el);
    return () => {
      window.removeEventListener("resize", measure);
      window.removeEventListener("scroll", measure, true);
      observer.disconnect();
    };
  }, []);

  if (!box) return null;
  return (
    <button
      type="button"
      className="ob-estop app-dialog-estop"
      id="app-dialog-estop"
      tabIndex={-1}
      style={box}
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => {
        document.getElementById("nav-estop").click();
        onTriggered();
      }}
      title="急停 0x18（与顶栏急停为同一动作）；不能替代控制器硬件急停"
    >
      <OctagonAlert size={16} aria-hidden="true" />
      <span>急停 0x18</span>
    </button>
  );
}
