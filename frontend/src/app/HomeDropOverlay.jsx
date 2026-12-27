import React from "react";
import { createPortal } from "react-dom";
import { AlertCircle, Download } from "lucide-react";
import { resolveDropPrompt } from "./homeDropState.js";
import "./homeDrop.css";

/**
 * 首页文件拖入提示遮罩：
 * - 仅桌面端拖动文件进入首页时显示，pointer-events: none 不干扰拖放与急停点击；
 * - 层级严格低于顶栏急停（--m-z-toast < --m-z-nav-estop），顶部留出 --estop-safe-top。
 */
export function HomeDropOverlay({ active = false, kind = "unknown" }) {
  if (!active) return null;
  const prompt = resolveDropPrompt(kind);
  const isWarn = prompt.tone === "warn";

  const node = (
    <div
      className="m-ui m-home-drop"
      data-testid="home-drop-overlay"
      data-drop-kind={kind}
      role="status"
      aria-live="polite"
    >
      <div className={`m-home-drop-box${isWarn ? " is-warn" : ""}`}>
        {isWarn ? (
          <AlertCircle className="m-home-drop-ic" aria-hidden="true" />
        ) : (
          <Download className="m-home-drop-ic" aria-hidden="true" />
        )}
        <b className="m-home-drop-title">{prompt.title}</b>
        <span className="m-home-drop-sub">{prompt.subtitle}</span>
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(node, document.body)
    : node;
}
