import React from "react";
import { Settings2, AlertTriangle, Activity, Radio, CheckCircle2, CircleHelp } from "lucide-react";

export function TwinMonitor({
  connectionView,
  onOpenConnection,
  effectiveTelemetry,
  channelSync,
  lastTelemetryAt,
  sampleControllerStatus,
  pollingTelemetry,
  setPollingTelemetry,
  hasZAxis,
  hasBufferTelemetry,
  safetySwitchStatus,
  peripherals,
}) {
  return (
    <section className="m-twin-group">
      <h3>控制器状态</h3>
        <div className="twin-card-body">
          <div className="conn-summary-card twin-conn-summary" id="twin-conn-summary">
            <div className="conn-summary-info">
              <span className={`conn-summary-dot is-${connectionView.statusTone}`} aria-hidden="true" />
              <span className="conn-summary-mode">{connectionView.modeLabel}</span>
              <span className="conn-summary-sep" aria-hidden="true">·</span>
              <span className={`conn-summary-target mono${connectionView.targetReady ? "" : " is-empty"}`}>
                {connectionView.targetText}
              </span>
              <span className="conn-summary-sep" aria-hidden="true">·</span>
              <span className={`conn-summary-status is-${connectionView.statusTone}`}>
                {connectionView.statusText}
              </span>
            </div>
            <button
              type="button"
              id="twin-open-connection"
              className="m-btn m-btn-sec wb-btn conn-summary-btn"
              onClick={onOpenConnection}
            >
              <Settings2 size={13} className="wb-icon" aria-hidden="true" />
              <span>修改连接</span>
            </button>
          </div>
          <div className="twin-telemetry-head">
            <span className={`ob-pill ob-pill--${effectiveTelemetry.tone || "off"}`}>
              <span>{channelSync.canSampleTelemetry ? effectiveTelemetry.stateLabel : "所选通道未连接"}</span>
            </span>
            <span className="twin-telemetry-time">
              {channelSync.canSampleTelemetry && lastTelemetryAt ? `采样于 ${lastTelemetryAt}` : "尚未采样"}
            </span>
          </div>

          {!channelSync.channelConnected && (
            <div className="twin-bounds-alert" id="twin-channel-unconnected-notice" role="status">
              <AlertTriangle size={13} />
              <span>{channelSync.reason}</span>
            </div>
          )}

          <div className="twin-row-actions">
            <button
              type="button"
              className="m-btn m-btn-sec"
              onClick={() => sampleControllerStatus(false)}
              id="btn-twin-sample-status"
              disabled={!channelSync.canSampleTelemetry}
              title={channelSync.canSampleTelemetry ? "向控制器查询一次当前位置与状态" : channelSync.reason}
            >
              <Activity size={13} />
              <span>刷新状态</span>
            </button>

            <button
              type="button"
              className={`btn ${pollingTelemetry ? "btn-hud-primary" : "btn-ghost"}`}
              onClick={() => setPollingTelemetry((v) => !v)}
              id="btn-twin-toggle-poll"
              disabled={!channelSync.canSampleTelemetry}
              title={channelSync.canSampleTelemetry ? "切换每 2 秒自动向控制器查询一次实时坐标" : channelSync.reason}
            >
              <Radio size={13} />
              <span>{pollingTelemetry ? "停止自动刷新" : "每 2 秒自动刷新"}</span>
            </button>
          </div>

          {/* MPos / WPos 机械与工作坐标对照表 */}
          <div className="twin-pos-table">
            <div className="twin-pos-row twin-pos-row--head">
              <span>坐标轴</span>
              <span>工作坐标</span>
              <span>机械坐标</span>
            </div>
            {(hasZAxis ? ["x", "y", "z"] : ["x", "y"]).map((axis) => (
              <div key={axis} className="twin-pos-row">
                <span className="twin-axis-tag">{axis.toUpperCase()} 轴</span>
                <b>{effectiveTelemetry.wpos ? `${effectiveTelemetry.wpos[axis].toFixed(3)} mm` : "—"}</b>
                <span>{effectiveTelemetry.mpos ? `${effectiveTelemetry.mpos[axis].toFixed(3)} mm` : "—"}</span>
              </div>
            ))}
          </div>

          {/* 运动队列与接收缓冲余量（仅在控制器实际汇报 Bf: 字段时显示） */}
          {hasBufferTelemetry && (
            <div className="twin-metrics-grid">
              <div className="twin-metric-box" title="控制器规划器空闲缓冲块数 (Bf)">
                <span>运动队列余量</span>
                <b>{effectiveTelemetry.bf?.plannerFree != null ? `${effectiveTelemetry.bf.plannerFree} 块` : "—"}</b>
              </div>
              <div className="twin-metric-box" title="控制器串口 / 网络接收缓冲余量 (RX)">
                <span>指令接收余量</span>
                <b>{effectiveTelemetry.bf?.rxBufferFree != null ? `${effectiveTelemetry.bf.rxBufferFree} B` : "—"}</b>
              </div>
            </div>
          )}

          {/* 限位与安全开关状态 */}
          <div className="twin-pins-box">
            <span className="twin-field-label">限位与安全开关</span>
            {effectiveTelemetry.pins?.active?.length > 0 ? (
              <div className="twin-pin-list">
                {effectiveTelemetry.pins.active.map((pin) => (
                  <span
                    key={pin.code}
                    className={`ob-pill ${pin.blocking ? "ob-pill--bad" : "ob-pill--warn"}`}
                  >
                    <AlertTriangle size={11} />
                    <span>{pin.label}</span>
                  </span>
                ))}
              </div>
            ) : (
              <div
                className={`twin-pin-state${safetySwitchStatus.state === "ok" ? " is-ok" : ""}`}
                data-switch-state={safetySwitchStatus.state}
              >
                {safetySwitchStatus.state === "ok" ? <CheckCircle2 size={13} /> : <CircleHelp size={13} />}
                <span>{safetySwitchStatus.text}</span>
              </div>
            )}
          </div>

          {peripherals && (
            <div className="twin-pins-box" id="twin-machine-peripherals">
              <span className="twin-field-label">固件外设与功率映射</span>
              <div className="twin-pin-state">
                <span>
                  {peripherals.airAssistLabel ? `气泵：${peripherals.airAssistLabel}` : ""}
                  {peripherals.airAssistLabel && peripherals.speedMap ? " · " : ""}
                  {peripherals.speedMap ? (
                    <span>
                      功率映射：<code>{peripherals.speedMap}</code>
                    </span>
                  ) : null}
                </span>
              </div>
              {peripherals.speedMapWarning ? (
                <div className="twin-bounds-alert" id="twin-speed-map-warning" role="note" style={{ marginTop: "6px" }}>
                  <AlertTriangle size={14} />
                  <span>{peripherals.speedMapWarning}</span>
                </div>
              ) : null}
            </div>
          )}

          {effectiveTelemetry.raw && (
            <code className="twin-raw-status" title="控制器原始状态报告">
              {effectiveTelemetry.raw}
            </code>
          )}
        </div>
    </section>
  );
}
