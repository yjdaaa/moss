import { useSyncExternalStore } from "react";

/**
 * 手机布局：触屏且窄屏，或触屏横放的矮屏。电脑窗口拉窄不算（指针是鼠标）。
 * 样式在 styles/19-phone.css，媒体条件必须与这里一致（phone-layout.test.mjs 会核对）。
 */
export const PHONE_QUERY = "(pointer: coarse) and (max-width: 900px), (pointer: coarse) and (max-height: 500px)";
/** 手机横放：高度不够同时放下展开的浮层和页面内容 */
export const PHONE_SHORT_QUERY = "(pointer: coarse) and (max-height: 500px)";

function useMediaQuery(query) {
  return useSyncExternalStore(
    (onChange) => {
      const list = window.matchMedia(query);
      list.addEventListener("change", onChange);
      return () => list.removeEventListener("change", onChange);
    },
    () => window.matchMedia(query).matches,
    () => false,
  );
}

export const usePhoneLayout = () => useMediaQuery(PHONE_QUERY);
/** 主要用手指操作（含平板），与屏幕大小无关 */
export const useTouchPointer = () => useMediaQuery("(pointer: coarse)");
export const usePhoneShort = () => useMediaQuery(PHONE_SHORT_QUERY);

const TEXT_ENTRY = 'textarea, select, [contenteditable="true"], input:not([type="checkbox"], [type="radio"], [type="range"], [type="file"], [type="button"], [type="color"])';
/** 软键盘至少占这么高；浏览器地址栏收放只有几十像素，不会误判 */
const KEYBOARD_MIN_PX = 140;

/**
 * 软键盘弹出时给 <html> 加 `is-keyboard-open`，底部导航随之收起，不会被键盘顶到输入框上。
 * 判据：正在输入，且可见高度比同一宽度下出现过的最大高度少了一个键盘。
 */
export function installKeyboardWatch(win = window) {
  const root = win.document.documentElement;
  const fullHeights = new Map();
  const update = () => {
    const viewport = win.visualViewport;
    const visible = viewport ? viewport.height * viewport.scale : win.innerHeight;
    const full = Math.max(fullHeights.get(win.innerWidth) || 0, visible);
    fullHeights.set(win.innerWidth, full);
    const typing = Boolean(win.document.activeElement?.matches(TEXT_ENTRY));
    root.classList.toggle("is-keyboard-open", typing && full - visible >= KEYBOARD_MIN_PX);
  };
  update();
  const targets = [[win, "resize"], [win.visualViewport, "resize"], [win.document, "focusin"], [win.document, "focusout"]];
  for (const [target, type] of targets) target?.addEventListener(type, update);
  return () => {
    for (const [target, type] of targets) target?.removeEventListener(type, update);
    root.classList.remove("is-keyboard-open");
  };
}
