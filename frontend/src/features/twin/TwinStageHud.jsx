// 三维数字孪生检查模式视口浮层：顶部读数卡、右侧竖排视角栏、底部图例与规格。
import React from "react";
import { Route, RotateCcw, Crosshair, Sun, Box, EyeOff, Eye } from "lucide-react";
import { CAMERA_PRESETS, DEFAULT_PRESET } from "../../twin/stageVisuals.js";

/**
 * 格式化三维视口激光出光读数：
 * - 不假设功率上限；仅当调用方传入可靠正数 `maxPower` 时才换算百分比，否则只显示原始功率值。
 */
export function formatTwinLaserHudLabel(pose, maxPower = null) {
  if (!pose?.laserOn) return "未出光";
  const powerVal = Math.round(Number(pose?.power) || 0);
  const maxVal = Number(maxPower);
  if (Number.isFinite(maxVal) && maxVal > 0) {
    const pct = Math.max(0, Math.min(100, Math.round((powerVal / maxVal) * 100)));
    return `出光，功率值 ${powerVal}（${pct}%）`;
  }
  return `出光，功率值 ${powerVal}`;
}

export function TwinStageHudTop({
  hudCollapsed,
  toggleHudCollapsed,
  isDirectHardwareCoord,
  pose,
  maxPower = null,
  readoutX,
  readoutY,
  showReadoutZ,
}) {
  return (
    <div className={`m-twin-hud-top${hudCollapsed ? " is-collapsed" : ""}`}>
      {hudCollapsed ? (
        <button
          type="button"
          className="m-twin-hud-collapse-btn is-collapsed"
          onClick={toggleHudCollapsed}
          title="展开浮层：显示坐标、激光状态与视角控制"
          aria-label="展开浮层"
        >
          <Eye size={13} />
          <span>展开浮层</span>
          <span className={`m-twin-laser-dot${pose?.laserOn ? " is-firing" : ""}`} />
        </button>
      ) : (
        <div className="m-twin-readout" aria-label={isDirectHardwareCoord ? "激光头实时坐标" : "刀路推演坐标"}>
          <div className={`m-twin-laser-badge${pose?.laserOn ? " is-firing" : ""}`}>
            <span className="m-twin-laser-dot" />
            <span>{formatTwinLaserHudLabel(pose, maxPower)}</span>
          </div>
          <div className="m-twin-readout-coords">
            <span className="m-twin-coord-chip">
              <span className="m-twin-coord-axis">X</span>
              <b>{readoutX.toFixed(2)}</b>
            </span>
            <span className="m-twin-coord-chip">
              <span className="m-twin-coord-axis">Y</span>
              <b>{readoutY.toFixed(2)}</b>
            </span>
            {showReadoutZ && (
              <span className="m-twin-coord-chip">
                <span className="m-twin-coord-axis">Z</span>
                <b>{(pose?.z ?? 0).toFixed(2)}</b>
              </span>
            )}
            <span className="m-twin-coord-chip m-twin-feed-chip">
              <span className="m-twin-coord-axis">F</span>
              <b>{Math.round(pose?.feedRate || 0)}</b>
              <small>mm/min</small>
            </span>
          </div>
        </div>
      )}
    </div>
  );
}

export function TwinStageViewRail({
  activePreset,
  selectPreset,
  showEnclosure,
  onToggleEnclosure,
  followHead,
  onToggleFollow,
  showRapid,
  onToggleRapid,
  brightMode,
  onToggleBrightMode,
  toggleHudCollapsed,
}) {
  return (
    <div className="m-twin-view-rail" role="toolbar" aria-label="三维视角控制">
      <div className="m-twin-view-group">
        {Object.entries(CAMERA_PRESETS).map(([key, item]) => (
          <button
            key={key}
            type="button"
            className={`m-twin-rail-btn${activePreset === key ? " is-active" : ""}`}
            onClick={() => selectPreset(key)}
            title={item.title}
            aria-pressed={activePreset === key}
          >
            {item.label}
          </button>
        ))}
      </div>
      <div className="m-twin-view-group">
        <button
          type="button"
          className={`m-twin-rail-btn m-twin-rail-icon${showEnclosure ? " is-active" : ""}`}
          onClick={onToggleEnclosure}
          title="显示/隐藏亚克力护罩、侧框与后置风扇"
          aria-label="亚克力护罩"
          aria-pressed={showEnclosure}
        >
          <Box size={14} />
          <span>护罩</span>
        </button>
        <button
          type="button"
          className={`m-twin-rail-btn m-twin-rail-icon${followHead ? " is-active" : ""}`}
          onClick={onToggleFollow}
          title="视角跟随激光头移动"
          aria-label="跟随刀头"
          aria-pressed={followHead}
        >
          <Crosshair size={14} />
          <span>跟随</span>
        </button>
        <button
          type="button"
          className={`m-twin-rail-btn m-twin-rail-icon${showRapid ? " is-active" : ""}`}
          onClick={onToggleRapid}
          title="显示/隐藏 G0 空移轨迹与方向箭头"
          aria-label="G0 空移"
          aria-pressed={showRapid}
        >
          <Route size={14} />
          <span>空移</span>
        </button>
        <button
          type="button"
          className={`m-twin-rail-btn m-twin-rail-icon${brightMode ? " is-active" : ""}`}
          onClick={onToggleBrightMode}
          title="切换明亮影棚光 / 暗场光"
          aria-label="提亮"
          aria-pressed={brightMode}
        >
          <Sun size={14} />
          <span>提亮</span>
        </button>
      </div>
      <div className="m-twin-view-group">
        <button
          type="button"
          className="m-twin-rail-btn m-twin-rail-icon"
          onClick={() => selectPreset(DEFAULT_PRESET)}
          title="复位到整机视角"
          aria-label="复位视角"
        >
          <RotateCcw size={14} />
          <span>复位</span>
        </button>
        <button
          type="button"
          className="m-twin-rail-btn m-twin-rail-icon"
          onClick={toggleHudCollapsed}
          title="隐藏浮层：隐藏视口上的文字与按钮，不遮挡三维画面"
          aria-label="收起浮层"
        >
          <EyeOff size={14} />
          <span>隐藏浮层</span>
        </button>
      </div>
    </div>
  );
}

export function TwinStageHudBottom({
  hasHardwareLimits,
  xMax,
  yMax,
  matName,
  matWidth,
  matHeight,
  matThick,
}) {
  return (
    <div className="m-twin-hud-bottom">
      <div className="m-twin-legend">
        <span className="m-twin-legend-item">
          <i className="m-twin-swatch m-twin-swatch--todo" />
          待雕刻
        </span>
        <span className="m-twin-legend-item">
          <i className="m-twin-swatch m-twin-swatch--cut" />
          已雕刻
        </span>
        <span className="m-twin-legend-item">
          <i className="m-twin-swatch m-twin-swatch--rapid" />
          空移
        </span>
        <span className="m-twin-legend-item">
          <i className="m-twin-swatch m-twin-swatch--area" />
          工作区
        </span>
      </div>
      <div className="m-twin-workspace-tag">
        <span>{hasHardwareLimits ? "实机行程" : "工作区"} · {xMax}×{yMax} mm</span>
        <span>
          {matName} {matWidth}×{matHeight}×{matThick} mm
        </span>
      </div>
    </div>
  );
}
