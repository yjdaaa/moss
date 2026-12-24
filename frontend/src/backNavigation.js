import { getTopmostModalContainer } from "./components/AppDialog.jsx";
import { OPEN_MENU_ATTR } from "./components/useMenuEscape.js";

const KEY_DRAWER = '[data-testid="key-manager-drawer-root"]';
const EXCALIDRAW_TEXT = ".excalidraw-wysiwyg";
const EXCALIDRAW_LAYERS = ".excalidraw .Modal, .excalidraw .dropdown-menu";

const EXCALIDRAW_SIDEBAR_CLOSE = '.excalidraw .sidebar [data-testid="sidebar-close"]';
/** Excalidraw 手机版的主菜单和样式面板不响应 Esc，也没有关闭按钮：再点一次打开它的按钮收起 */
const EXCALIDRAW_MAIN_MENU = ".excalidraw--mobile .App-toolbar-content .dropdown-menu";
const EXCALIDRAW_MENU_TOGGLE = ".excalidraw--mobile .main-menu-trigger";
const EXCALIDRAW_STYLE_PANEL = ".excalidraw .App-mobile-menu";
const EXCALIDRAW_STYLE_TOGGLE = ".excalidraw .App-toolbar-content > .ToolIcon_type_button--show";

const visible = (selector) =>
  [...document.querySelectorAll(selector)].find((el) => el.checkVisibility()) || null;

/** 在目标上按一次 Esc，返回是否有弹窗认领。复用各弹窗自己的 Esc 逻辑：谁在最上层、忙碌时能不能关、草稿要不要先确认。 */
function pressEscape(target) {
  const event = new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true });
  target.dispatchEvent(event);
  return event.defaultPrevented;
}

/**
 * 关掉最上层的弹窗、抽屉或菜单。
 * 返回 `"closed"`；`"blocked"` 表示最上层现在关不掉（正在发送、正在生成）；`"none"` 表示没有东西开着。
 */
export function closeTopLayer() {
  const modal = visible(".ob-select-popover") || getTopmostModalContainer() || visible(KEY_DRAWER);
  if (modal) {
    const focused = document.activeElement;
    const dialog = modal.matches('[role="dialog"], [role="alertdialog"]')
      ? modal
      : modal.querySelector('[role="dialog"], [role="alertdialog"]') || modal;
    return pressEscape(dialog.contains(focused) ? focused : dialog) ? "closed" : "blocked";
  }
  const toggle =
    visible(".draw-drawer.is-open #draw-drawer-close")
    || visible(EXCALIDRAW_SIDEBAR_CLOSE)
    || (visible(EXCALIDRAW_MAIN_MENU) && visible(EXCALIDRAW_MENU_TOGGLE))
    || (visible(EXCALIDRAW_STYLE_PANEL) && !visible(EXCALIDRAW_TEXT) && visible(EXCALIDRAW_STYLE_TOGGLE));
  // Excalidraw 自己处理 Esc，但不标记 defaultPrevented
  const board = visible(EXCALIDRAW_LAYERS) || visible(EXCALIDRAW_TEXT);
  if (toggle && !visible(".excalidraw .Modal")) {
    toggle.click();
    return "closed";
  }
  if (board) {
    pressEscape(board);
    return "closed";
  }
  const menu = visible(`[${OPEN_MENU_ATTR}]`);
  if (menu) return pressEscape(menu) ? "closed" : "blocked";
  return "none";
}
