import React from "react";
import { RefreshCw, AlertTriangle, ShieldAlert, CheckCircle2, CircleHelp, OctagonAlert } from "lucide-react";
import { MAX_XY_TRAVEL_MM, hasToolpathGeometry } from "./twinState.js";
import { pressEstop } from "../../shared/job/usePageEstop.js";

export function TwinLimits({
  workspace,
  updateManualWorkspaceLimits,
  canEditProfiles,
  machineLimits,
  handleRestoreHardwareLimits,
  handleSyncMachineCapabilities,
  probingDevice,
  travelDraft,
  handleManualTravelInput,
  flushPendingTravelSave,
  travelInputError,
  setTravelDraft,
  limitsSourceLabel,
  limitsExceedWarning,
  boundsWarning,
  toolpath,
}) {
  return (
    <section className="m-twin-card">
      <div className="m-twin-card-head">
        <h3>行程与安全</h3>
        <button
          type="button"
          className="m-btn m-btn-sec m-btn-sm"
          onClick={handleSyncMachineCapabilities}
          disabled={probingDevice}
          id="btn-twin-sync-limits"
          title="从已连接的 FluidNC / GRBL 控制器读取实机行程配置（不会覆盖手填值）"
        >
          <RefreshCw size={13} aria-hidden="true" />
          <span>{probingDevice ? "读取中..." : "读取实机行程"}</span>
        </button>
      </div>

      <div className="m-twin-card-body">
        <div className="m-twin-chip-row">
          <button
            type="button"
            className={`m-btn m-btn-sec m-btn-sm m-twin-preset-btn${workspace.xTravelMm === 100 && workspace.yTravelMm === 100 ? " is-active" : ""}`}
            onClick={() => updateManualWorkspaceLimits({ x_travel_mm: 100, y_travel_mm: 100 })}
            disabled={!canEditProfiles}
            title={canEditProfiles ? "手动设为 100×100 mm 行程" : "只读客户端不可修改机器行程，请在电脑主窗口修改"}
          >
            <span>100×100 满行程</span>
          </button>
          <button
            type="button"
            className={`m-btn m-btn-sec m-btn-sm m-twin-preset-btn${workspace.xTravelMm === 90 && workspace.yTravelMm === 90 ? " is-active" : ""}`}
            onClick={() => updateManualWorkspaceLimits({ x_travel_mm: 90, y_travel_mm: 90 })}
            disabled={!canEditProfiles}
            title={canEditProfiles ? "四周预留 5mm 安全边距 (90×90 mm 安全雕刻区)" : "只读客户端不可修改机器行程，请在电脑主窗口修改"}
          >
            <span>90×90 安全区</span>
          </button>
          {machineLimits.has_manual ? (
            <button
              type="button"
              id="btn-twin-restore-hardware-limits"
              className="m-btn m-btn-sec m-btn-sm m-twin-preset-btn"
              onClick={handleRestoreHardwareLimits}
              disabled={!canEditProfiles}
              title={canEditProfiles ? "清除本连接目标的手填行程，恢复为固件上报值（未上报时回退默认 100×100 mm）" : "只读客户端不可修改机器行程，请在电脑主窗口修改"}
            >
              <span>恢复为固件值</span>
            </button>
          ) : null}
        </div>

        {/* 雕刻机可调范围微调 (20 ~ 2000 mm) */}
        <div className="m-twin-metrics">
          <label className="m-twin-metric-field">
            <span>X 轴可调行程 (≤2000mm)</span>
            <input
              type="number"
              min={20}
              max={MAX_XY_TRAVEL_MM}
              step={1}
              value={travelDraft.x !== null ? travelDraft.x : workspace.xTravelMm}
              disabled={!canEditProfiles}
              onChange={(e) => handleManualTravelInput("x", e.target.value)}
              onBlur={() => {
                flushPendingTravelSave();
                if (!travelInputError.x) setTravelDraft((prev) => ({ ...prev, x: null }));
              }}
              className="m-twin-num-input m-twin-num-input--full m-mono"
              aria-label="X 轴可调行程 (mm)"
            />
          </label>
          <label className="m-twin-metric-field">
            <span>Y 轴可调行程 (≤2000mm)</span>
            <input
              type="number"
              min={20}
              max={MAX_XY_TRAVEL_MM}
              step={1}
              value={travelDraft.y !== null ? travelDraft.y : workspace.yTravelMm}
              disabled={!canEditProfiles}
              onChange={(e) => handleManualTravelInput("y", e.target.value)}
              onBlur={() => {
                flushPendingTravelSave();
                if (!travelInputError.y) setTravelDraft((prev) => ({ ...prev, y: null }));
              }}
              className="m-twin-num-input m-twin-num-input--full m-mono"
              aria-label="Y 轴可调行程 (mm)"
            />
          </label>
          <div className="m-twin-metric-cell m-twin-metric-cell--wide" id="twin-limits-source">
            <span>行程来源</span>
            <b className="m-mono">{limitsSourceLabel}</b>
          </div>
        </div>

        {travelInputError.x || travelInputError.y ? (
          <div className="m-twin-alert is-bad" id="twin-travel-input-error" role="alert">
            <AlertTriangle size={15} aria-hidden="true" />
            <span>
              {[
                travelInputError.x ? `X 轴：${travelInputError.x}` : "",
                travelInputError.y ? `Y 轴：${travelInputError.y}` : "",
              ].filter(Boolean).join("；")}
            </span>
          </div>
        ) : null}

        {limitsExceedWarning ? (
          <div className="m-twin-alert is-bad" id="twin-limits-exceed-warning" role="alert">
            <AlertTriangle size={15} aria-hidden="true" />
            <span>{limitsExceedWarning}</span>
          </div>
        ) : null}

        {boundsWarning ? (
          <div className="m-twin-alert is-bad" role="alert">
            <ShieldAlert size={15} aria-hidden="true" />
            <span>{boundsWarning}</span>
          </div>
        ) : hasToolpathGeometry(toolpath) ? (
          <div className="m-twin-alert is-ok">
            <CheckCircle2 size={15} aria-hidden="true" />
            <span>刀路包络完全处于机台有效行程范围内</span>
          </div>
        ) : (
          <div className="m-twin-pin-state" id="twin-bounds-empty">
            <CircleHelp size={14} aria-hidden="true" />
            <span>还没有刀路，未检查行程</span>
          </div>
        )}

        <button
          type="button"
          className="m-estop m-twin-estop"
          data-estop="true"
          onClick={() => void pressEstop()}
          title="发送 0x18 软件复位；紧急情况请按机器实体急停"
        >
          <OctagonAlert size={17} aria-hidden="true" />
          <span>紧急停止（软件复位）</span>
        </button>
      </div>
    </section>
  );
}
