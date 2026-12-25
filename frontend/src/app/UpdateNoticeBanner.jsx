import React from "react";
import { appUpdateAvailable } from "../appUpdate.js";
import { isRemoteMode } from "../authSession.js";

export function UpdateNoticeBanner({ startupUpdate, dismissedVersion, onOpen, onDismiss }) {
  if (!startupUpdate?.has_update || isRemoteMode() || dismissedVersion === startupUpdate.latest_version) {
    return null;
  }
  return (
    <div
      className="app-update-banner"
      id="app-update-banner"
      role="status"
      title={startupUpdate.current_version ? `当前 v${startupUpdate.current_version}` : undefined}
    >
      <span className="app-update-banner-text">
        新版本 <strong className="mono">MOSS v{startupUpdate.latest_version}</strong>
        {startupUpdate.prerelease ? " · 预览版" : ""}
      </span>
      <button type="button" className="app-update-banner-btn" id="app-update-banner-open" onClick={onOpen}>
        {appUpdateAvailable() ? "立即更新" : "查看"}
      </button>
      <button
        type="button"
        className="app-update-banner-dismiss"
        id="app-update-banner-dismiss"
        aria-label="稍后提醒"
        title="稍后提醒"
        onClick={() => onDismiss(startupUpdate.latest_version)}
      >
        ×
      </button>
    </div>
  );
}
