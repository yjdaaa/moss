import { useCallback, useEffect, useState } from "react";
import { showAlert, showConfirm } from "../ui/appDialog.js";

/**
 * 桌面端关闭窗口请求监听、偏好读取与执行（shell.md 3.7）。
 * Tauri 事件监听是异步的，卸载早于注册完成时立刻注销。
 */
export function useWindowClose() {
  const [open, setOpen] = useState(false);

  const close = useCallback(() => setOpen(false), []);

  const executeDesktopAction = useCallback(async (action) => {
    const invoke = window.__TAURI__?.core?.invoke;
    const command = action === "tray"
      ? "minimize_to_tray"
      : action === "exit"
        ? "exit_application"
        : null;

    if (!invoke || !command) {
      if (action === "exit") {
        if (
          await showConfirm("确定要退出 MOSS 激光控制系统吗？", {
            title: "退出程序",
            tone: "warning",
            danger: true,
            confirmText: "退出",
          })
        ) {
          window.close();
          document.body.innerHTML =
            "<div style='display:grid;place-items:center;height:100vh;background:#09090b;color:#ff3b5c;font-family:sans-serif;'><h2>MOSS 会话已安全终止，请关闭本页面</h2></div>";
        }
        return true;
      }
      return false;
    }

    try {
      await invoke(command);
      return true;
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      console.error(`执行桌面关闭命令 ${command} 失败`, error);
      await showAlert(detail, { title: "关闭操作失败", tone: "error" });
      return false;
    }
  }, []);

  const triggerCloseHandling = useCallback(async () => {
    let pref = "ask";
    try {
      pref = globalThis.localStorage?.getItem("moss_close_action") || "ask";
    } catch (_error) {
      // 存储被禁用时按“每次询问”处理
    }
    if (pref === "tray") {
      void executeDesktopAction("tray");
    } else if (pref === "exit") {
      void executeDesktopAction("exit");
    } else {
      setOpen(true);
    }
  }, [executeDesktopAction]);

  const confirm = useCallback(
    async (action, remember) => {
      if (remember) {
        try {
          globalThis.localStorage?.setItem("moss_close_action", action);
        } catch (_error) {
          // 存储被禁用：本次照常执行，只是不记住选择
        }
      }
      const succeeded = await executeDesktopAction(action);
      if (succeeded) {
        setOpen(false);
      }
    },
    [executeDesktopAction],
  );

  useEffect(() => {
    window.addEventListener("moss:close-requested", triggerCloseHandling);

    let disposed = false;
    let unlistenTauri = null;
    if (window.__TAURI__?.event?.listen) {
      window.__TAURI__.event
        .listen("moss:close-requested", triggerCloseHandling)
        .then((unlisten) => {
          if (disposed) {
            unlisten();
          } else {
            unlistenTauri = unlisten;
          }
        })
        .catch((error) => {
          console.error("注册桌面关闭事件失败", error);
        });
    }

    return () => {
      disposed = true;
      window.removeEventListener("moss:close-requested", triggerCloseHandling);
      if (unlistenTauri) unlistenTauri();
    };
  }, [triggerCloseHandling]);

  return { open, close, confirm };
}
