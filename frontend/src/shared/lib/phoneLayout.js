import { useSyncExternalStore } from "react";

/**
 * 「是不是手机 / 平板布局」全站只在这里判断一次，写成 <html> 上的类名；样式只认类名，
 * 不再各写一份媒体条件——横屏手机宽 850～960，正好跨过 900 断点，两边各判各的就会混用两套排版。
 *
 * - `is-phone`：触屏，且宽 ≤ 900px 或高 ≤ 500px（含竖放的平板，沿用底部导航壳与触屏深色）；
 * - `is-handset`：其中的手机本身（不含短边 ≥ 600px 的平板）；
 * - `is-phone-landscape`：手机横放（高 ≤ 500px 且宽 ≥ 600px）；
 * - `is-tablet`：触屏、短边 ≥ 600px 且不是手机横放（竖放与横放平板均命中）；
 * - `is-tablet-portrait`：竖放平板（带底部导航壳，但设备/设置/材料走两栏且各页利用宽幅）；
 * - `is-tablet-landscape`：横放平板（保持电脑两栏与顶栏，按手指触控放大至 ≥ 44px）。
 */
const TOUCH_QUERY = "(pointer: coarse)";
const PHONE_MAX_WIDTH = 900;
const TABLET_MIN_SHORT_EDGE = 600;
const SHORT_MAX_HEIGHT = 500;
/** 竖屏弹出键盘后也很矮，靠宽度和横放区分 */
const LANDSCAPE_MIN_WIDTH = 600;

export function resolvePhoneLayout({ touch, width, height }) {
  const isTouch = Boolean(touch);
  const short = height <= SHORT_MAX_HEIGHT;
  const phone = isTouch && (width <= PHONE_MAX_WIDTH || short);
  const landscape = phone && short && width >= LANDSCAPE_MIN_WIDTH;
  const shortEdge = Math.min(width, height);
  const tablet = isTouch && shortEdge >= TABLET_MIN_SHORT_EDGE && !landscape;
  const tabletPortrait = tablet && phone;
  const tabletLandscape = tablet && !phone;
  const handset = phone && !tablet;
  return {
    touch: isTouch,
    phone,
    landscape,
    handset,
    tablet,
    tabletPortrait,
    tabletLandscape,
  };
}

const DESKTOP = resolvePhoneLayout({ touch: false, width: 1280, height: 800 });
let layout = DESKTOP;
const listeners = new Set();

function subscribe(listener) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

const useLayoutFlag = (key) => useSyncExternalStore(subscribe, () => layout[key], () => DESKTOP[key]);
export const usePhoneLayout = () => useLayoutFlag("phone");
export const usePhoneLandscape = () => useLayoutFlag("landscape");
export const useHandsetLayout = () => useLayoutFlag("handset");
export const useTabletLayout = () => useLayoutFlag("tablet");
export const useTabletPortrait = () => useLayoutFlag("tabletPortrait");
export const useTabletLandscape = () => useLayoutFlag("tabletLandscape");

const DESKTOP_SPLIT_MIN_WIDTH = 900;
const SPLIT_WIDTH_QUERY = `(min-width: ${DESKTOP_SPLIT_MIN_WIDTH}px)`;

function subscribeSplitWidth(onChange) {
  if (typeof window === "undefined") return () => {};
  const list = typeof window.matchMedia === "function" ? window.matchMedia(SPLIT_WIDTH_QUERY) : null;
  list?.addEventListener("change", onChange);
  window.addEventListener("resize", onChange);
  return () => {
    list?.removeEventListener("change", onChange);
    window.removeEventListener("resize", onChange);
  };
}

function getSplitWidthSnapshot() {
  if (typeof window === "undefined") return false;
  const width = window.document?.documentElement?.clientWidth || window.innerWidth;
  if (Number.isFinite(width) && width > 0) return width >= DESKTOP_SPLIT_MIN_WIDTH;
  return typeof window.matchMedia === "function" ? window.matchMedia(SPLIT_WIDTH_QUERY).matches : false;
}

/** 电脑宽屏（≥ 900 px）、横放平板与竖放平板启用左右两栏（手机竖屏/横屏始终单列，绝不误入两栏）。 */
export function useDesktopSplitLayout() {
  const phone = usePhoneLayout();
  const tabletPortrait = useTabletPortrait();
  const wide = useSyncExternalStore(subscribeSplitWidth, getSplitWidthSnapshot, () => false);
  return tabletPortrait || (!phone && wide);
}

/** 主要用手指操作（含平板），与屏幕大小无关 */
export const useTouchPointer = () =>
  useSyncExternalStore(
    (onChange) => {
      const list = window.matchMedia(TOUCH_QUERY);
      list.addEventListener("change", onChange);
      return () => list.removeEventListener("change", onChange);
    },
    () => window.matchMedia(TOUCH_QUERY).matches,
    () => false,
  );

const TEXT_ENTRY = 'textarea, select, [contenteditable="true"], input:not([type="checkbox"], [type="radio"], [type="range"], [type="file"], [type="button"], [type="color"])';
/** 软键盘至少占这么高；浏览器地址栏收放只有几十像素，不会误判 */
const KEYBOARD_MIN_PX = 140;

/**
 * 首次渲染前调用一次，之后随窗口变化更新类名并通知组件。
 * 软键盘弹出只让页面变矮：正在输入且宽度没变时保持原布局，否则横放的平板一打字就会跳成手机布局；
 * 同时加 `is-keyboard-open` 收起底部导航，免得被键盘顶到输入框上。
 */
export function installPhoneLayout(win = window) {
  const root = win.document.documentElement;
  const touch = win.matchMedia(TOUCH_QUERY);
  const fullHeights = new Map();
  let lastWidth = -1;
  const update = () => {
    const width = root.clientWidth;
    const typing = Boolean(win.document.activeElement?.matches(TEXT_ENTRY));
    const viewport = win.visualViewport;
    const visible = viewport ? viewport.height * viewport.scale : win.innerHeight;
    const full = Math.max(fullHeights.get(width) || 0, visible);
    fullHeights.set(width, full);
    root.classList.toggle("is-keyboard-open", typing && full - visible >= KEYBOARD_MIN_PX);

    if (typing && width === lastWidth) return;
    lastWidth = width;
    const next = resolvePhoneLayout({ touch: touch.matches, width, height: root.clientHeight });
    root.classList.toggle("is-phone", next.phone);
    root.classList.toggle("is-handset", next.handset);
    root.classList.toggle("is-phone-landscape", next.landscape);
    root.classList.toggle("is-tablet", next.tablet);
    root.classList.toggle("is-tablet-portrait", next.tabletPortrait);
    root.classList.toggle("is-tablet-landscape", next.tabletLandscape);
    if (Object.keys(next).every((key) => next[key] === layout[key])) return;
    layout = next;
    for (const listener of listeners) listener();
  };
  update();
  win.addEventListener("resize", update);
  win.visualViewport?.addEventListener("resize", update);
  win.document.addEventListener("focusin", update);
  win.document.addEventListener("focusout", update);
  touch.addEventListener("change", update);
}
