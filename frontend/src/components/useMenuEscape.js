import { useEffect, useRef } from "react";
import { getTopmostModalContainer } from "../ui/modalStack.js";

/**
 * 页面内浮层菜单（切换运行方式、更多）打开时带的属性。
 * 模型配置器在 window 捕获阶段拦 Esc 清待确认草稿，看到带这个属性的菜单就让开，先关菜单。
 */
export const OPEN_MENU_ATTR = "data-open-menu";

/** 菜单打开期间按 Esc 先关菜单，焦点在不在菜单里都一样；上面还压着弹窗时交给弹窗处理。 */
export function useMenuEscape(open, onEscape) {
  const onEscapeRef = useRef(onEscape);
  useEffect(() => {
    onEscapeRef.current = onEscape;
  });
  useEffect(() => {
    if (!open) return undefined;
    const onKeyDown = (event) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (getTopmostModalContainer() || document.querySelector('[data-testid="key-manager-drawer-root"]')) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      onEscapeRef.current();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open]);
}
