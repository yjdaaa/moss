// 系统通知的发送方（融合技术书 r89）：只负责“发出去”和“点了之后回到哪”，不执行任何动作。
//
// - 桌面端（Tauri）：调用自家命令 `desktop_notify`，只传 `{ category, count }`，正文由 Rust 按类别拼；
//   点通知后 Rust 把主窗口带到前台并发 `moss:notification-click`（只带类别），这里据此取回导航目标。
// - 浏览器开发模式：有 `Notification` 且用户已允许时用它，同样只写类别和数量；
// - 其他环境（Android、不支持的浏览器）：静默不发，应用内提示照常显示。
import { notifyBody } from "./alertsState.js";

export const NOTIFICATION_CLICK_EVENT = "moss:notification-click";

function tauriInvoke(win) {
  return typeof win?.__TAURI__?.core?.invoke === "function" ? win.__TAURI__.core.invoke : null;
}

function tauriListen(win) {
  return typeof win?.__TAURI__?.event?.listen === "function" ? win.__TAURI__.event.listen : null;
}

/**
 * @param {{ win?: Window, WebNotification?: typeof Notification }} [env] 测试可注入
 * @returns {{ kind: "tauri" | "web" | "noop", notify: (item: {category: string, count?: number, target?: object}) => Promise<boolean>, onClick: (handler: (target: object | null, category: string) => void) => () => void }}
 */
export function createNotifier({ win = globalThis.window, WebNotification = globalThis.Notification } = {}) {
  const invoke = tauriInvoke(win);
  const listen = tauriListen(win);
  const baseKind = invoke ? "tauri" : typeof WebNotification === "function" ? "web" : "noop";
  const targets = new Map();
  let clickHandler = null;
  let webAsked = false;
  let tauriUnsupported = false;
  let webDenied = false;

  function currentKind() {
    if (baseKind === "tauri") return tauriUnsupported ? "noop" : "tauri";
    if (baseKind === "web") {
      const permission = WebNotification.permission;
      if (permission === "denied" || (webDenied && permission !== "granted")) return "noop";
      return "web";
    }
    return "noop";
  }

  async function notifyWeb({ category, count }) {
    let permission = WebNotification.permission;
    if (permission === "default" && !webAsked) {
      // 只在第一次需要时问一次；浏览器要求用户手势时拿不到授权就保持静默
      webAsked = true;
      try {
        permission = await WebNotification.requestPermission();
      } catch {
        permission = "denied";
      }
    }
    if (permission === "denied") webDenied = true;
    if (permission !== "granted") return false;
    try {
      const note = new WebNotification("MOSS", { body: notifyBody(category, count), tag: `moss-${category}` });
      note.onclick = () => {
        try {
          win?.focus?.();
          note.close?.();
        } catch {
          // 关不掉也不影响回到窗口
        }
        clickHandler?.(targets.get(category) ?? null, category);
      };
      return true;
    } catch {
      return false;
    }
  }

  return {
    get kind() {
      return currentKind();
    },
    async notify(item) {
      if (!item?.category) return false;
      targets.set(item.category, item.target ?? null);
      const activeKind = currentKind();
      if (activeKind === "tauri") {
        try {
          const result = await invoke("desktop_notify", { input: { category: item.category, count: item.count ?? 1 } });
          if (result?.reason === "unsupported") tauriUnsupported = true;
          return Boolean(result?.shown);
        } catch {
          return false;
        }
      }
      if (activeKind === "web") return notifyWeb(item);
      return false;
    },
    onClick(handler) {
      clickHandler = handler;
      if (baseKind !== "tauri" || tauriUnsupported || !listen) return () => {};
      let disposed = false;
      let unlisten = null;
      Promise.resolve(
        listen(NOTIFICATION_CLICK_EVENT, (event) => {
          const category = typeof event?.payload?.category === "string" ? event.payload.category : "";
          handler(targets.get(category) ?? null, category);
        }),
      )
        .then((fn) => {
          if (disposed) fn?.();
          else unlisten = fn;
        })
        .catch(() => {});
      return () => {
        disposed = true;
        clickHandler = null;
        unlisten?.();
      };
    },
  };
}
