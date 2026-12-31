import React from "react";
import { Settings2, AlertTriangle, Activity, Radio, CheckCircle2, CircleHelp } from "lucide-react";
import { Dot, Pill, Warn } from "../../ui/index.js";

function mapPillTone(tone) {
  if (tone === "ok") return "ok";
  if (tone === "warn") return "warn";
  if (tone === "bad") return "bad";
  return "neutral";
}

function mapDotTone(tone) {
  if (tone === "ok") return "ok";
  if (tone === "warn") return "warn";
  if (tone === "bad") return "bad";
  return "neutral";
}

/** 解析控制器实时报文状态与采样时间展示：区分“从未读取”与“曾收到报文后收不到/离线”。 */
export function resolveTwinTelemetryStatusView({
  channelSync = null,
  effectiveTelemetry = null,
  lastTelemetryAt = null,
} = {}) {
  const canSample = Boolean(channelSync?.canSampleTelemetry);
  const online = Boolean(effectiveTelemetry?.online);
  const priorTime = typeof lastTelemetryAt === "string" ? lastTelemetryAt.trim() : "";
  const hasPrior = Boolean(priorTime);

  if (canSample && online) {
    return {
      label: effectiveTelemetry.stateLabel || "在线",
      tone: mapPillTone(effectiveTelemetry.tone),
      timeText: hasPrior ? `采样于 ${priorTime}` : "",
    };
  }
  if (hasPrior) {
    return {
      label: canSample ? "已收不到机器报文" : "已离线 · 收不到机器报文",
      tone: "warn",
      timeText: `最后采样于 ${priorTime}`,
    };
  }
  if (!canSample) {
    return {
      label: "所选通道未连接",
      tone: "neutral",
      timeText: "",
    };
  }
  return {
    label: "尚未读取状态",
    tone: "neutral",
    timeText: "",
  };
}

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
  const telemetryStatus = resolveTwinTelemetryStatusView({
    channelSync,
    effectiveTelemetry,
    lastTelemetryAt,
  });

  return (
    <section className="m-twin-card">
      <div className="m-twin-card-head">
        <h3>控制器状态</h3>
        {telemetryStatus.timeText ? (
          <span className="m-twin-telemetry-time m-mono">{telemetryStatus.timeText}</span>
        ) : null}
      </div>

      <div className="m-twin-card-body">
        <div className="m-twin-conn-summary" id="twin-conn-summary">
          <div className="m-twin-conn-info">
            <span className="m-twin-source-tag">连接通道</span>
            <Dot tone={mapDotTone(connectionView.statusTone)} />
            <span className="m-twin-conn-mode">{connectionView.modeLabel}</span>
            <span className="m-twin-conn-sep" aria-hidden="true">·</span>
            <span className={`m-twin-conn-target m-mono${connectionView.targetReady ? "" : " is-empty"}`}>
              {connectionView.targetText}
            </span>
            <span className="m-twin-conn-sep" aria-hidden="true">·</span>
            <span className={`m-twin-conn-status is-${connectionView.statusTone}`}>
              {connectionView.statusText}
            </span>
          </div>
          <button
            type="button"
            id="twin-open-connection"
            className="m-btn m-btn-sec m-btn-sm"
            onClick={onOpenConnection}
          >
            <Settings2 size={13} aria-hidden="true" />
            <span>修改连接</span>
          </button>
        </div>

        <div className="m-twin-telemetry-head">
          <div className="m-twin-telemetry-status">
            <span className="m-twin-source-tag">实时报文</span>
            <Pill tone={telemetryStatus.tone} id="twin-telemetry-state">
              {telemetryStatus.label}
            </Pill>
          </div>
          <div className="m-twin-chip-row">
            <button
              type="button"
              className="m-btn m-btn-sec m-btn-sm"
              onClick={() => sampleControllerStatus(false)}
              id="btn-twin-sample-status"
              disabled={!channelSync.canSampleTelemetry}
              title={channelSync.canSampleTelemetry ? "向控制器查询一次当前位置与状态" : channelSync.reason}
            >
              <Activity size={13} aria-hidden="true" />
              <span>刷新状态</span>
            </button>

            <button
              type="button"
              className={`m-btn m-btn-sm ${pollingTelemetry ? "m-btn-pri" : "m-btn-sec"}`}
              onClick={() => setPollingTelemetry((v) => !v)}
              id="btn-twin-toggle-poll"
              disabled={!channelSync.canSampleTelemetry}
              title={channelSync.canSampleTelemetry ? "切换每 2 秒自动向控制器查询一次实时坐标" : channelSync.reason}
            >
              <Radio size={13} aria-hidden="true" />
              <span>{pollingTelemetry ? "停止自动刷新" : "每 2 秒自动刷新"}</span>
            </button>
          </div>
        </div>

        {!channelSync.channelConnected && (
          <Warn tone="warn" id="twin-channel-unconnected-notice" role="status">
            {channelSync.reason}
          </Warn>
        )}

        {/* MPos / WPos 机械与工作坐标对照表 */}
        <div className="m-twin-pos-table">
          <div className="m-twin-pos-row m-twin-pos-row--head">
            <span>坐标轴</span>
            <span>工作坐标</span>
            <span>机械坐标</span>
          </div>
          {(hasZAxis ? ["x", "y", "z"] : ["x", "y"]).map((axis) => (
            <div key={axis} className="m-twin-pos-row">
              <span className="m-twin-axis-tag">{axis.toUpperCase()} 轴</span>
              <b className="m-mono">{effectiveTelemetry.wpos ? `${effectiveTelemetry.wpos[axis].toFixed(3)} mm` : "—"}</b>
              <span className="m-mono">{effectiveTelemetry.mpos ? `${effectiveTelemetry.mpos[axis].toFixed(3)} mm` : "—"}</span>
            </div>
          ))}
        </div>

        {/* 运动队列与接收缓冲余量（仅在控制器实际汇报 Bf: 字段时显示） */}
        {hasBufferTelemetry && (
          <div className="m-twin-metrics">
            <div className="m-twin-metric-cell" title="控制器规划器空闲缓冲块数 (Bf)">
              <span>运动队列余量</span>
              <b className="m-mono">{effectiveTelemetry.bf?.plannerFree != null ? `${effectiveTelemetry.bf.plannerFree} 块` : "—"}</b>
            </div>
            <div className="m-twin-metric-cell" title="控制器串口 / 网络接收缓冲余量 (RX)">
              <span>指令接收余量</span>
              <b className="m-mono">{effectiveTelemetry.bf?.rxBufferFree != null ? `${effectiveTelemetry.bf.rxBufferFree} B` : "—"}</b>
            </div>
          </div>
        )}

        {/* 限位与安全开关状态（安全信息不可收起） */}
        <div className="m-twin-safety-row">
          <span className="m-twin-field-label">限位与安全开关</span>
          {effectiveTelemetry.pins?.active?.length > 0 ? (
            <div className="m-twin-pin-list">
              {effectiveTelemetry.pins.active.map((pin) => (
                <Pill key={pin.code} tone={pin.blocking ? "bad" : "warn"}>
                  <AlertTriangle size={12} aria-hidden="true" />
                  <span>{pin.label}</span>
                </Pill>
              ))}
            </div>
          ) : (
            <div
              className={`m-twin-pin-state${safetySwitchStatus.state === "ok" ? " is-ok" : ""}`}
              data-switch-state={safetySwitchStatus.state}
            >
              {safetySwitchStatus.state === "ok" ? <CheckCircle2 size={14} aria-hidden="true" /> : <CircleHelp size={14} aria-hidden="true" />}
              <span>{safetySwitchStatus.text}</span>
            </div>
          )}
        </div>

        {peripherals && (
          <div className="m-twin-safety-row" id="twin-machine-peripherals">
            <span className="m-twin-field-label">气泵与功率映射</span>
            <div className="m-twin-pin-state">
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
              <Warn tone="warn" id="twin-speed-map-warning" role="note">
                {peripherals.speedMapWarning}
              </Warn>
            ) : null}
          </div>
        )}

        {effectiveTelemetry.raw && (
          <details className="m-twin-fold">
            <summary className="m-twin-fold-summary">
              <span>控制器原始报文</span>
            </summary>
            <div className="m-twin-fold-body">
              <code className="m-twin-raw-status m-mono" title="控制器原始状态报告">
                {effectiveTelemetry.raw}
              </code>
            </div>
          </details>
        )}
      </div>
    </section>
  );
}
