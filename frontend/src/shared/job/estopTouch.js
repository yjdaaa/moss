const ESTOP_BUTTONS = ".ob-estop, .btn-estop-large, .job-dock-pill-estop, .job-dock-estop-bar button, [data-estop]";
/** 抬手触发之后，浏览器可能再补发一次 click：最多等这么久 */
const NATIVE_CLICK_MS = 400;

/**
 * 触屏与触控笔在急停按钮上抬手就触发，不等浏览器的 click（2026-12-24，融合技术书 r137）：
 * 屏幕上另有手指按着、按得久或稍微滑动时，浏览器不派发 click，急停会按空。鼠标与键盘不变。
 * 返回卸载函数。
 */
export function installEstopTouch() {
  const pressed = new Map();
  let ignoreClickUntil = 0;
  const press = (event) => {
    const button = event.pointerType === "mouse" ? null : event.target?.closest?.(ESTOP_BUTTONS);
    if (button) pressed.set(event.pointerId, button);
  };
  const lift = (event) => {
    const button = pressed.get(event.pointerId);
    pressed.delete(event.pointerId);
    if (!button?.contains(document.elementFromPoint(event.clientX, event.clientY))) return;
    button.click();
    ignoreClickUntil = performance.now() + NATIVE_CLICK_MS;
  };
  const cancel = (event) => pressed.delete(event.pointerId);
  // 补发的 click 可能落到急停收起弹窗后露出来的按钮上，所以不看落点一律拦下；键盘触发的 detail 为 0，不拦
  const swallow = (event) => {
    if (!event.isTrusted || event.detail === 0 || performance.now() > ignoreClickUntil) return;
    ignoreClickUntil = 0;
    event.preventDefault();
    event.stopPropagation();
  };
  window.addEventListener("pointerdown", press, true);
  window.addEventListener("pointerup", lift, true);
  window.addEventListener("pointercancel", cancel, true);
  window.addEventListener("click", swallow, true);
  return () => {
    window.removeEventListener("pointerdown", press, true);
    window.removeEventListener("pointerup", lift, true);
    window.removeEventListener("pointercancel", cancel, true);
    window.removeEventListener("click", swallow, true);
  };
}
