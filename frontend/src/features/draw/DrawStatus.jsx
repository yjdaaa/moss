import React from "react";

export function DrawStatus({ status, hint, warning, alert, undoClear }) {
  return (
    <div id="draw-status-bar" className="m-draw-status" aria-live="polite">
      {alert || (status && <span id="draw-status-text" title={status} role="status">{status}</span>)}
      {!alert && <span id="draw-tool-hint">{hint}</span>}
      {warning && <span id="draw-sync-warning" title={warning} role="alert">暂未同步到本机服务</span>}
      {undoClear && <button id="draw-undo-clear-chip" onClick={undoClear}>撤销清空</button>}
    </div>
  );
}
