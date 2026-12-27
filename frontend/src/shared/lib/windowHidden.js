import { isTauriHost } from "../../authSession.js";
import { CAMERA_WINDOW_HIDDEN_EVENT } from "../../cameraState.js";

/**
 * 主窗口收进托盘时通知一次。桌面端由 Rust 发 Tauri 事件，页面上的 `visibilitychange` 不会触发，必须用 `event.listen` 收。
 * 返回 `{ ready, stop }`：`ready` 在监听注册完后给出是否真的收得到通知；注册途中就 `stop` 的，注册完立即注销。
 */
export function listenWindowHidden(onHidden) {
  if (!isTauriHost()) return { ready: Promise.resolve(true), stop: () => {} };
  let stopped = false;
  let unlisten = null;
  const ready = Promise.resolve()
    .then(() => window.__TAURI__.event.listen(CAMERA_WINDOW_HIDDEN_EVENT, onHidden))
    .then((off) => {
      if (stopped) off();
      else unlisten = off;
      return true;
    })
    .catch(() => false);
  return {
    ready,
    stop: () => {
      stopped = true;
      unlisten?.();
    },
  };
}
