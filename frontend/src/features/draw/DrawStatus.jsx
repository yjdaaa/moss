import React from "react";
import { X } from "lucide-react";

export function DrawStatus({ status, sticky, onDismiss, hint, warning, alert, boardNotice, undoClear }) {
  return (
    <div id="draw-status-bar" className="m-draw-status" aria-live="polite">
      {alert || (status && <span id="draw-status-text" title={status} role="status">{status}</span>)}
      {!alert && status && sticky && <button id="draw-status-close" aria-label="知道了" onClick={onDismiss}><X size={14} aria-hidden="true" /></button>}
      {!alert && <span id="draw-tool-hint">{hint}</span>}
      {boardNotice && <span id="draw-board-overflow" role="status">{boardNotice}</span>}
      {warning && <span id="draw-sync-warning" title={warning} role="alert">暂未同步到本机服务</span>}
      {undoClear && <button id="draw-undo-clear-chip" onClick={undoClear}>撤销清空</button>}
    </div>
  );
}
