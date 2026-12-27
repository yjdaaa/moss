import React from "react";
import { RefreshCw, AlertTriangle, ShieldAlert, CheckCircle2, CircleHelp } from "lucide-react";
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
    <section className="m-twin-group">
      <h3>行程与安全</h3>
        <div className="twin-card-body">
          <div className="twin-row-actions">
            <button
              type="button"
              className={`m-btn m-btn-sec twin-speed-btn ${workspace.xTravelMm === 100 && workspace.yTravelMm === 100 ? "active" : ""}`}
              onClick={() => updateManualWorkspaceLimits({ x_travel_mm: 100, y_travel_mm: 100 })}
              disabled={!canEditProfiles}
              title={canEditProfiles ? "手动设为 100×100 mm 行程" : "只读客户端不可修改机器行程，请在电脑主窗口修改"}
            >
              <span>100×100 满行程</span>
            </button>
            <button
              type="button"
              className={`m-btn m-btn-sec twin-speed-btn ${workspace.xTravelMm === 90 && workspace.yTravelMm === 90 ? "active" : ""}`}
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
                className="m-btn m-btn-sec twin-speed-btn"
                onClick={handleRestoreHardwareLimits}
                disabled={!canEditProfiles}
                title={canEditProfiles ? "清除本连接目标的手填行程，恢复为固件上报值（未上报时回退默认 100×100 mm）" : "只读客户端不可修改机器行程，请在电脑主窗口修改"}
              >
                <span>恢复为固件值</span>
              </button>
            ) : null}
            <button
              type="button"
              className="m-btn m-btn-sec twin-speed-btn"
              onClick={handleSyncMachineCapabilities}
              disabled={probingDevice}
              id="btn-twin-sync-limits"
              title="从已连接的 FluidNC / GRBL 控制器读取实机行程配置（不会覆盖手填值）"
            >
              <RefreshCw size={13} />
              <span>{probingDevice ? "读取中..." : "读取实机行程"}</span>
            </button>
          </div>

          {/* 雕刻机可调范围微调 (20 ~ 2000 mm) */}
          <div className="twin-metrics-grid">
            <label className="twin-metric-box">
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
                className="text-input"
                aria-label="X 轴可调行程 (mm)"
              />
            </label>
            <label className="twin-metric-box">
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
                className="text-input"
                aria-label="Y 轴可调行程 (mm)"
              />
            </label>
            <div className="twin-metric-box twin-metric-box--wide" id="twin-limits-source">
              <span>行程来源</span>
              <b>{limitsSourceLabel}</b>
            </div>
          </div>
          {travelInputError.x || travelInputError.y ? (
            <div className="twin-bounds-alert" id="twin-travel-input-error" role="alert">
              <AlertTriangle size={15} />
              <span>
                {[
                  travelInputError.x ? `X 轴：${travelInputError.x}` : "",
                  travelInputError.y ? `Y 轴：${travelInputError.y}` : "",
                ].filter(Boolean).join("；")}
              </span>
            </div>
          ) : null}
          {limitsExceedWarning ? (
            <div className="twin-bounds-alert" id="twin-limits-exceed-warning" role="alert">
              <AlertTriangle size={15} />
              <span>{limitsExceedWarning}</span>
            </div>
          ) : null}
          {boundsWarning ? (
            <div className="twin-bounds-alert" role="alert">
              <ShieldAlert size={15} />
              <span>{boundsWarning}</span>
            </div>
          ) : hasToolpathGeometry(toolpath) ? (
            <div className="twin-bounds-ok">
              <CheckCircle2 size={14} />
              <span>刀路包络完全处于机台有效行程范围内</span>
            </div>
          ) : (
            <div className="twin-pin-state" id="twin-bounds-empty">
              <CircleHelp size={13} />
              <span>还没有刀路，未检查行程</span>
            </div>
          )}

          <button
            type="button"
            className="btn-estop-large"
            onClick={() => void pressEstop()}
            title="发送 0x18 软件复位；紧急情况请按机器实体急停"
          >
            <AlertTriangle size={16} />
            <span>紧急停止（软件复位）</span>
          </button>
        </div>
    </section>
  );
}
