import { useEffect, useLayoutEffect } from "react";
import { getTopmostModalContainer, isTopmostModalBackdrop } from "./AppDialog.jsx";
import { getVisibleEmergencyBarFocusables } from "./modalStack.js";

const useIsomorphicLayoutEffect = typeof window !== "undefined" ? useLayoutEffect : useEffect;

export const MODAL_FOCUSABLE_SELECTOR =
  'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

const NON_TEXT_INPUT_TYPES = new Set([
  "button",
  "checkbox",
  "color",
  "file",
  "hidden",
  "image",
  "radio",
  "range",
  "reset",
  "submit",
]);

/**
 * 判断元素是否为模态框外部正在使用的输入框 / 文本域 / 下拉或可编辑区（自动弹出卡片时不抢走焦点）。
 */
export function isExternalTextEntry(el, dialogEl = null) {
  if (!el || typeof el !== "object") return false;
  if (dialogEl && typeof dialogEl.contains === "function" && dialogEl.contains(el)) return false;
  if (el.disabled || el.readOnly) return false;
  const tag = typeof el.tagName === "string" ? el.tagName.toUpperCase() : "";
  if (tag === "TEXTAREA" || tag === "SELECT") return true;
  if (tag === "INPUT") {
    const type = typeof el.type === "string" ? el.type.toLowerCase() : "text";
    return !NON_TEXT_INPUT_TYPES.has(type);
  }
  if (el.isContentEditable === true) return true;
  const ce = typeof el.getAttribute === "function" ? el.getAttribute("contenteditable") : null;
  return ce === "" || ce === "true" || ce === "plaintext-only";
}

function resolveSendOverlayTarget(el) {
  if (!el || typeof el !== "object") return null;
  if (typeof el.classList?.contains === "function" && el.classList.contains("send-overlay")) return el;
  if (el.id === "send-overlay") return el;
  const nested = typeof el.querySelector === "function"
    ? el.querySelector("#send-overlay, .send-overlay")
    : null;
  return nested && typeof nested === "object" ? nested : null;
}

/**
 * 在模态框打开时选择初始聚焦目标（纯逻辑，便于单测）。
 * 当 `preserveInputFocus` 为真且当前焦点在模态框外的输入控件中时返回 null。
 */
export function resolveModalInitialFocus({
  dialogEl,
  preferredEl = null,
  activeElement = null,
  previousFocus = null,
  preserveInputFocus = false,
}) {
  const currentFocus = activeElement ?? previousFocus;
  if (preserveInputFocus && isExternalTextEntry(currentFocus, dialogEl)) {
    return null;
  }
  if (preferredEl && !preferredEl.disabled && typeof preferredEl.focus === "function") {
    return preferredEl;
  }
  const first = dialogEl?.querySelector?.(MODAL_FOCUSABLE_SELECTOR);
  return first && typeof first.focus === "function" ? first : null;
}

/**
 * 模态框卸载 / 隐藏时选择要恢复或移交焦点的目标元素（纯逻辑，便于单测）。
 * 若栈顶变成 `.send-overlay.show`，聚焦浮层容器本身（补齐 `tabIndex=-1`）而非「取消任务」按钮。
 */
export function resolveModalCleanupFocus({ topModal, previousFocus, activeElement, doc = null }) {
  if (topModal) {
    if (
      previousFocus
      && typeof topModal.contains === "function"
      && topModal.contains(previousFocus)
      && typeof previousFocus.focus === "function"
    ) {
      return previousFocus;
    }
    if (typeof topModal.contains === "function" && !topModal.contains(activeElement)) {
      const sendOverlayEl = resolveSendOverlayTarget(topModal);
      if (sendOverlayEl) {
        if (typeof sendOverlayEl.getAttribute === "function" && sendOverlayEl.getAttribute("tabindex") === null) {
          sendOverlayEl.setAttribute?.("tabindex", "-1");
        } else if (!sendOverlayEl.getAttribute && (typeof sendOverlayEl.tabIndex !== "number" || sendOverlayEl.tabIndex >= 0)) {
          sendOverlayEl.tabIndex = -1;
        }
        return typeof sendOverlayEl.focus === "function" ? sendOverlayEl : null;
      }
      const fallback = topModal.querySelector?.(MODAL_FOCUSABLE_SELECTOR);
      return fallback && typeof fallback.focus === "function" ? fallback : null;
    }
    return null;
  }
  if (
    previousFocus
    && typeof previousFocus.focus === "function"
    && typeof doc?.contains === "function"
    && doc.contains(previousFocus)
  ) {
    return previousFocus;
  }
  return null;
}

export function resolveModalTabWrap({ dialogEl, activeElement, shiftKey = false, doc = globalThis.document }) {
  if (!dialogEl || typeof dialogEl.querySelectorAll !== "function") return null;
  const dialogFocusables = Array.from(dialogEl.querySelectorAll(MODAL_FOCUSABLE_SELECTOR));
  const barFocusables = getVisibleEmergencyBarFocusables(MODAL_FOCUSABLE_SELECTOR, doc);
  const focusables = barFocusables.length > 0 ? [...dialogFocusables, ...barFocusables] : dialogFocusables;
  if (focusables.length === 0) return null;
  const first = focusables[0];
  const last = focusables[focusables.length - 1];
  const barEl = barFocusables.length > 0 ? doc?.getElementById?.("emergency-alert-bar") : null;
  const inDialog = typeof dialogEl.contains === "function" ? dialogEl.contains(activeElement) : dialogFocusables.includes(activeElement);
  const inBar = Boolean(barEl && typeof barEl.contains === "function" && barEl.contains(activeElement));
  if ((!inDialog && !inBar) || activeElement === dialogEl || activeElement === barEl) {
    return shiftKey ? last : first;
  }
  const idx = focusables.indexOf(activeElement);
  if (idx === -1) return shiftKey ? last : first;
  if (shiftKey && idx === 0) return last;
  if (!shiftKey && idx === focusables.length - 1) return first;
  // 跨弹窗与红条交界时显式接管，避免浏览器按 DOM 顺序跑出当前弹窗之外
  if (barFocusables.length > 0) {
    if (!shiftKey && idx === dialogFocusables.length - 1) return barFocusables[0];
    if (shiftKey && idx === dialogFocusables.length) return dialogFocusables[dialogFocusables.length - 1];
  }
  return null;
}

/**
 * 模态弹窗焦点管理：
 * 1. 打开时记录触发前焦点，并将焦点移入 initialFocusRef（或弹窗内首个可聚焦控件）；
 * 2. 按 Tab / Shift+Tab 时若当前弹窗位于最顶层，将焦点锁定在弹窗内部循环；
 * 3. 关闭卸载时将焦点还原给打开前的触发控件。
 */
export function useModalFocusTrap({
  backdropRef,
  dialogRef,
  initialFocusRef = null,
  enabled = true,
  preserveInputFocus = false,
}) {
  useIsomorphicLayoutEffect(() => {
    if (!enabled || typeof document === "undefined" || typeof window === "undefined") return undefined;
    const previousFocus = document.activeElement;
    const backdropEl = backdropRef?.current || null;
    if (!backdropEl || isTopmostModalBackdrop(backdropEl)) {
      const target = resolveModalInitialFocus({
        dialogEl: dialogRef?.current,
        preferredEl: initialFocusRef?.current,
        activeElement: document.activeElement,
        previousFocus,
        preserveInputFocus,
      });
      if (target && target !== document.activeElement) {
        target.focus();
      }
    }
    return () => {
      const topModal = getTopmostModalContainer(document, window, backdropEl);
      const target = resolveModalCleanupFocus({
        topModal,
        previousFocus,
        activeElement: document.activeElement,
        doc: document,
      });
      if (target && target !== document.activeElement) {
        target.focus();
      }
    };
    // 仅在弹窗打开与关闭/卸载时捕获/还原焦点
  }, [enabled]);

  useEffect(() => {
    if (!enabled || typeof window === "undefined") return undefined;
    const onKey = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key !== "Tab" || !dialogRef?.current || !isTopmostModalBackdrop(backdropRef?.current)) return;
      const target = resolveModalTabWrap({
        dialogEl: dialogRef.current,
        activeElement: typeof document !== "undefined" ? document.activeElement : null,
        shiftKey: Boolean(e.shiftKey),
      });
      if (target && typeof target.focus === "function") {
        e.preventDefault();
        target.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [enabled, backdropRef, dialogRef]);
}
