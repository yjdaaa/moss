import React from "react";
import { Link2, Settings2, Unlink } from "lucide-react";
import { connectedTargetMismatch, connectionSummaryView } from "../../shared/device/deviceConnection.js";
import { FoldHeader } from "../FoldHeader.jsx";
import { WbCard } from "../WorkbenchCanvas.jsx";

/**
 * 雕刻工作台 ① 通信链路卡：
 * 展示全站共用的连接方式、目标地址与连接状态；已填地址时支持就地一键「连接 / 断开」，点击「修改连接」打开统一的设备连接面板。
 */
export function WorkbenchLinkCard({
  connectionForm,
  connectionStatus,
  onOpenConnection,
  onConnect = null,
  onDisconnect = null,
  busy = false,
  hasActiveJob = false,
}) {
  const view = connectionSummaryView(connectionForm, connectionStatus);
  const connected = Boolean(connectionStatus?.connected);
  const mismatch = Boolean(connectedTargetMismatch(connectionStatus, connectionForm));
  const selectedConnected = connected && !mismatch;
  return (
    <WbCard id="link" className="hud-card ob-card" label="通信链路">
      <FoldHeader id="wb-link" title="通信链路" />
      <div className="conn-summary-card" id="wb-link-summary">
        <div className="conn-summary-info">
          <span className={`conn-summary-dot is-${view.statusTone}`} aria-hidden="true" />
          <span className="conn-summary-mode">{view.modeLabel}</span>
          <span className="conn-summary-sep" aria-hidden="true">·</span>
          <span className={`conn-summary-target mono${view.targetReady ? "" : " is-empty"}`}>{view.targetText}</span>
          <span className="conn-summary-sep" aria-hidden="true">·</span>
          <span className={`conn-summary-status is-${view.statusTone}`}>{view.statusText}</span>
        </div>
        <div className="conn-summary-actions">
          {!selectedConnected && view.targetReady && onConnect ? (
            <button
              type="button"
              id="wb-quick-connect"
              className="btn btn-hud-primary wb-btn conn-summary-btn"
              onClick={onConnect}
              disabled={busy || hasActiveJob}
              title="连接当前配置的激光雕刻机"
            >
              <Link2 size={13} className="wb-icon" aria-hidden="true" />
              <span>{busy ? "连接中…" : "连接"}</span>
            </button>
          ) : null}
          {connected && onDisconnect ? (
            <button
              type="button"
              id="wb-quick-disconnect"
              className="btn btn-ghost wb-btn conn-summary-btn"
              onClick={onDisconnect}
              disabled={busy || hasActiveJob}
              title={hasActiveJob ? "正在加工或存在待确认停机任务，不能断开连接" : "断开当前激光机连接"}
            >
              <Unlink size={13} className="wb-icon" aria-hidden="true" />
              <span>{busy ? "断开中…" : "断开"}</span>
            </button>
          ) : null}
          <button
            type="button"
            id="wb-open-connection"
            className="btn btn-ghost wb-btn conn-summary-btn"
            onClick={onOpenConnection}
          >
            <Settings2 size={13} className="wb-icon" aria-hidden="true" />
            <span>修改连接</span>
          </button>
        </div>
      </div>
    </WbCard>
  );
}
