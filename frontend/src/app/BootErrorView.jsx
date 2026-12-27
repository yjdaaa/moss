import { Button, Spinner, Sheet } from "../ui/index.js";
import "../ui/pages/tools.css";
import React, { useState } from "react";
import { backendStartupErrorText, isRemoteMode } from "../shared/api/authSession.js";
import { clearRemoteOrigin } from "../shared/api/remoteHost.js";

export function RouteLoadingCard() {
  return <div className="m-tools-loading" aria-busy="true"><Spinner label="正在载入工作区…" /></div>;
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
    <Sheet open canClose={false} layer="dialog" size="sm" className="m-tools-dialog"
      headerLeft={null} headerRight={null} title={remote ? "无法连接电脑 MOSS" : "MOSS 后端无法启动"}
      footer={<Button variant="pri" onClick={() => window.location.reload()}>重试</Button>}
    >
      <main role="alert">
        <p className="m-tools-note">{remote ? "手机当前设置为连接电脑上的 MOSS。" : "无法连接本机服务，请检查是否已有 MOSS 实例运行。"}</p>
        {backendStartupErrorText(error) && <pre className="m-boot-error">{backendStartupErrorText(error)}</pre>}
        {tauriInvoke && <Button id="boot-open-app-log" onClick={() => void openAppLogs()}>打开日志文件夹</Button>}
        {remote && (
          <Button onClick={() => {
            clearRemoteOrigin();
            window.location.reload();
          }}>改用手机本机模式</Button>
        )}
        {logNotice && <p role="status">{logNotice}</p>}
      </main>
    </Sheet>
  );
}
