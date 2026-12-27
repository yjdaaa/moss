import React, { useState } from "react";
import { backendStartupErrorText, isRemoteMode } from "../shared/api/authSession.js";
import { clearRemoteOrigin } from "../shared/api/remoteHost.js";

export function RouteLoadingCard() {
  return (
    <div className="ob-page ob-route-loading" aria-busy="true">
      <div className="ob-card ob-route-loading-card">
        <span className="ob-route-spinner" aria-hidden="true" />
        <span>正在载入工作区…</span>
      </div>
    </div>
  );
}

export function BootErrorView({ error }) {
  const remote = isRemoteMode();
  const tauriInvoke = !remote && typeof window.__TAURI__?.core?.invoke === "function"
    ? window.__TAURI__.core.invoke
    : null;
  const [logNotice, setLogNotice] = useState("");
  const openAppLogs = async () => {
    if (!tauriInvoke) return;
    setLogNotice("");
    try {
      await tauriInvoke("open_app_log_dir");
    } catch (openErr) {
      setLogNotice(String(openErr?.message ?? openErr));
    }
  };
  return (
    <main role="alert" className="boot-grid">
      <h1 className="boot-heading">{remote ? "无法连接电脑 MOSS" : "MOSS 后端无法启动"}</h1>
      <p>{remote ? "手机当前设置为连接电脑上的 MOSS。" : "无法连接本机服务，请检查是否已有 MOSS 实例运行。"}</p>
      {backendStartupErrorText(error) && (
        <pre className="boot-code">{backendStartupErrorText(error)}</pre>
      )}
      <div className="voice-actions">
        <button type="button" onClick={() => window.location.reload()}>重试</button>
        {tauriInvoke && (
          <button type="button" id="boot-open-app-log" className="boot-btn" onClick={() => void openAppLogs()}>
            打开日志文件夹
          </button>
        )}
        {remote && (
          <button
            type="button"
            className="boot-btn"
            onClick={() => {
              clearRemoteOrigin();
              window.location.reload();
            }}
          >
            改用手机本机模式
          </button>
        )}
      </div>
      {logNotice && <p role="status">{logNotice}</p>}
    </main>
  );
}
