import React from "react";
import { RotateCcw, SkipBack, SkipForward, RefreshCw } from "lucide-react";

export function TwinPlaybackDetails({
  setSimPlaying,
  setSimProgressImmediate,
  stepByLine,
  simLoop,
  handleToggleSimLoop,
  activePose,
  toolpath,
  activeLayerStatus,
}) {
  return (
    <section className="m-twin-card m-twin-playback" aria-label="推演单步与刀路行">
      <div className="m-twin-playback-bar">
        <div className="m-twin-step-group">
          <button
            type="button"
            className="m-btn m-btn-sec m-btn-sm m-twin-icon-btn"
            onClick={() => {
              setSimPlaying(false);
              setSimProgressImmediate(0);
            }}
            title="重置到刀路起点 (0,0)"
            aria-label="重置到刀路起点"
          >
            <RotateCcw size={14} aria-hidden="true" />
          </button>

          <button
            type="button"
            className="m-btn m-btn-sec m-btn-sm m-twin-icon-btn"
            onClick={() => stepByLine(-1)}
            title="退回上一段轨迹"
            aria-label="退回上一段轨迹"
          >
            <SkipBack size={14} aria-hidden="true" />
          </button>

          <button
            type="button"
            className="m-btn m-btn-sec m-btn-sm m-twin-icon-btn"
            onClick={() => stepByLine(1)}
            title="步进下一段轨迹"
            aria-label="步进下一段轨迹"
          >
            <SkipForward size={14} aria-hidden="true" />
          </button>
        </div>

        <button
          type="button"
          id="btn-twin-loop"
          aria-pressed={simLoop}
          className={`m-btn m-btn-sec m-btn-sm m-twin-loop-btn${simLoop ? " is-active" : ""}`}
          onClick={handleToggleSimLoop}
          title={simLoop ? "当前已开启循环推演，点击关闭循环" : "当前为单次推演，点击开启循环推演"}
        >
          <RefreshCw size={13} aria-hidden="true" />
          <span>{simLoop ? "循环：开启" : "循环：关闭"}</span>
        </button>
      </div>

      <div className="m-twin-gcode-ticker">
        <span className="m-twin-gcode-line m-mono">
          第 {activePose.lineNumber || 0} / {toolpath.totalLines} 行
        </span>
        {activeLayerStatus ? (
          <span
            className={`m-twin-layer-pill${activeLayerStatus.isCut ? " is-cut" : ""}`}
            id="twin-timeline-layer"
          >
            {activeLayerStatus.progressText}
          </span>
        ) : null}
        <code className="m-twin-gcode-code m-mono">
          {activePose.rawLine || "等待刀路指令"}
        </code>
        <span className="m-twin-traveled m-mono">
          已走 {(activePose.traveledMm || 0).toFixed(1)} / {toolpath.totalLengthMm.toFixed(1)} mm · F
          {Math.round(activePose.feedRate || 0)} mm/min
        </span>
      </div>
    </section>
  );
}
