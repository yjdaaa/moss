/**
 * 统一模态层栈判定（跨旧弹窗、新 Sheet / Picker / AppDialog）。
 * 所有新弹层的外层容器统一带 `data-modal-layer`，按真实可见性与 z-index 比较决定谁在最顶层。
 */

export const MODAL_LAYER_ATTR = "data-modal-layer";
export const MODAL_LAYER_SELECTOR =
  `.mat-modal-backdrop, .modal-backdrop, .send-overlay.show, [${MODAL_LAYER_ATTR}]`;

function isExcluded(el, excludeEl) {
  if (!excludeEl || !el) return false;
  if (el === excludeEl) return true;
  if (typeof excludeEl.contains === "function" && excludeEl.contains(el)) return true;
  return false;
}

export function isEscapeKeyEvent(event) {
  const matched = Boolean(
    event
    && event.key === "Escape"
    && !event.defaultPrevented
    && !event.isComposing
    && event.keyCode !== 229,
  );
  if (!matched) return false;
  // 焦点在展开的紧急红条列表内按 Esc：只收起红条列表，不关掉背后的弹层或下拉
  if (typeof document !== "undefined") {
    const list = document.getElementById("emergency-alert-list");
    const bar = list ? document.getElementById("emergency-alert-bar") : null;
    if (bar && (bar.contains(event.target) || bar.contains(document.activeElement))) {
      return false;
    }
  }
  return true;
}

/**
 * 返回当前可见模态栈的最顶层容器（`[data-testid="app-dialog"]` 始终优先于其他业务弹层）。
 */
export function getTopmostModalContainer(doc = globalThis.document, win = globalThis.window, excludeEl = null) {
  if (!doc) return null;
  const appDialog = doc.querySelector?.('[data-testid="app-dialog"]');
  if (appDialog && !isExcluded(appDialog, excludeEl)) return appDialog;

  const all = Array.from(doc.querySelectorAll?.(MODAL_LAYER_SELECTOR) || []);
  const visible = all.filter((el) => {
    if (isExcluded(el, excludeEl)) return false;
    const style = win?.getComputedStyle?.(el);
    if (!style) return true;
    if (style.display === "none" || style.visibility === "hidden") return false;
    // 带 data-modal-layer 的弹层关闭即卸载，全透明只说明淡入刚开始；此时漏掉它，Esc 会落到下面一层
    return el.hasAttribute?.(MODAL_LAYER_ATTR) || Number(style.opacity || "1") > 0;
  });
  if (visible.length === 0) return null;

  let topmost = null;
  let topZ = -Infinity;
  for (const el of visible) {
    const z = el.closest?.(".ob-main")
      ? 1
      : Number.parseInt(win?.getComputedStyle?.(el)?.zIndex ?? "0", 10) || 0;
    if (z >= topZ) {
      topZ = z;
      topmost = el;
    }
  }
  return topmost;
}

/**
 * 判断给定模态遮罩是否为当前可见模态栈的最顶层。
 */
export function isTopmostModalBackdrop(backdropEl, doc = globalThis.document, win = globalThis.window) {
  if (!backdropEl || !doc) return true;
  const appDialog = doc.querySelector?.('[data-testid="app-dialog"]');
  if (appDialog) {
    if (backdropEl === appDialog) return true;
    if (typeof backdropEl.contains === "function" && backdropEl.contains(appDialog)) return true;
    return false;
  }
  const topmost = getTopmostModalContainer(doc, win);
  // 自己被隐藏（例如画板切到别的页面）时不算顶层，不响应按键
  if (!topmost) return win?.getComputedStyle?.(backdropEl)?.display !== "none";
  return topmost === backdropEl;
}

/**
 * 读取全站唯一紧急提醒红条内当前真正可见且可聚焦的控件（排除桌面端 display:none 的折叠开关），
 * 供 AppDialog 与 useModalFocusTrap 共用，确保任何弹窗打开时 Tab 都能直达红条按钮。
 */
export function getVisibleEmergencyBarFocusables(selector, doc = globalThis.document, win = globalThis.window) {
  const bar = doc?.getElementById?.("emergency-alert-bar");
  if (!bar || typeof bar.querySelectorAll !== "function") return [];
  const view = doc?.defaultView || win;
  return Array.from(bar.querySelectorAll(selector)).filter((el) => {
    if (typeof el.getClientRects === "function" && el.getClientRects().length === 0) return false;
    if (typeof view?.getComputedStyle === "function") {
      const style = view.getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden") return false;
    }
    return true;
  });
}
