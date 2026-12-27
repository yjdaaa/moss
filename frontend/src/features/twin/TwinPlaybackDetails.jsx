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
    <div className="m-twin-playback-details">
      <div className="m-twin-buttons">

                <button
                  type="button"
                  className="m-btn m-btn-sec btn-icon"
                  onClick={() => {
                    setSimPlaying(false);
                    setSimProgressImmediate(0);
                  }}
                  title="重置到刀路起点 (0,0)"
                >
                  <RotateCcw size={13} />
                </button>

                <button
                  type="button"
                  className="m-btn m-btn-sec btn-icon"
                  onClick={() => stepByLine(-1)}
                  title="退回上一段轨迹"
                >
                  <SkipBack size={13} />
                </button>

                <button
                  type="button"
                  className="m-btn m-btn-sec btn-icon"
                  onClick={() => stepByLine(1)}
                  title="步进下一段轨迹"
                >
                  <SkipForward size={13} />
                </button>

                <button
                  type="button"
                  id="btn-twin-loop"
                  aria-pressed={simLoop}
                  className={`m-btn m-btn-sec twin-speed-btn twin-loop-btn ${simLoop ? "active is-looping" : ""}`}
                  onClick={handleToggleSimLoop}
                  title={simLoop ? "当前已开启循环推演，点击关闭循环" : "当前为单次推演，点击开启循环推演"}
                >
                  <RefreshCw size={12} />
                  <span>{simLoop ? "循环：开启" : "循环：关闭"}</span>
                </button>
      </div>
              <div className="twin-gcode-ticker">
                <span className="twin-gcode-line-badge">
                  第 {activePose.lineNumber || 0} / {toolpath.totalLines} 行
                </span>
                {activeLayerStatus ? (
                  <span
                    className={`twin-gcode-layer-badge${activeLayerStatus.isCut ? " is-cut" : ""}`}
                    id="twin-timeline-layer"
                  >
                    {activeLayerStatus.progressText}
                  </span>
                ) : null}
                <code className="twin-gcode-code">
                  {activePose.rawLine || "等待刀路指令"}
                </code>
                <span className="twin-traveled-tag">
                  已走 {(activePose.traveledMm || 0).toFixed(1)} / {toolpath.totalLengthMm.toFixed(1)} mm · F
                  {Math.round(activePose.feedRate || 0)} mm/min
                </span>
              </div>
    </div>
  );
}
