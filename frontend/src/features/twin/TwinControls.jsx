import React from "react";
import { Pause, Play } from "lucide-react";
import { Dot, IconButton, Range, Segmented } from "../../ui/index.js";

const VIEW_OPTIONS = [
  { value: "machine", label: "看机器" },
  { value: "art", label: "看图案" },
];

export function TwinControls({
  view,
  setView,
  hideViewToggle = false,
  stageDisabled,
  liveActive,
  liveProgress,
  playbackPlaying,
  canControlPlayback,
  togglePlayback,
  progressValue,
  seekPlayback,
  elapsedText,
  totalText,
}) {
  return (
    <div className="m-twin-controls" data-testid="twin-controls">
      {!hideViewToggle ? (
        <Segmented
          size="sm"
          label="查看视角"
          value={view}
          onChange={setView}
          disabled={stageDisabled}
          options={VIEW_OPTIONS}
          className="m-twin-view-seg"
          data-testid="twin-view-segmented"
        />
      ) : null}

      {liveActive ? (
        <div className="m-twin-live-status" role="status" data-testid="twin-live-status">
          <Dot tone={liveProgress.known ? "ok" : "warn"} />
          <span className="m-num">{liveProgress.label}</span>
        </div>
      ) : (
        <>
          <IconButton
            shape="round"
            label={playbackPlaying ? "暂停" : "播放"}
            disabled={!canControlPlayback}
            onClick={togglePlayback}
            className="m-twin-play-btn"
            data-testid="twin-play-btn"
          >
            {playbackPlaying ? (
              <Pause aria-hidden="true" />
            ) : (
              <Play aria-hidden="true" className="m-twin-play-icon" />
            )}
          </IconButton>

          <Range
            min={0}
            max={1000}
            step={1}
            value={progressValue}
            disabled={!canControlPlayback}
            onChange={(val) => seekPlayback(val / 1000)}
            aria-label="雕刻进度"
            aria-valuetext={`${elapsedText} / ${totalText}`}
            className="m-twin-scrubber"
            data-testid="twin-scrubber"
          />

          <span
            className="m-twin-time m-num"
            data-testid="twin-elapsed-time"
            title={canControlPlayback ? `预计总时长 ${totalText}` : undefined}
          >
            {elapsedText}
          </span>
        </>
      )}
    </div>
  );
}
