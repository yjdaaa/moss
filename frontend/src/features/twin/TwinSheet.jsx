import React, { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Box, FileWarning, Pause, Play } from "lucide-react";
import { onEstopPressed } from "../../shared/job/estopBus.js";
import {
  Button,
  Dot,
  Empty,
  IconButton,
  Pill,
  Range,
  Segmented,
  Sheet,
  Spinner,
  useTheme,
} from "../../ui/index.js";
import {
  resolvePoseAtLine,
  resolvePoseAtProgress,
  resolveTwinHeadPose,
} from "./twinState.js";
import { useTwinToolpath } from "./useTwinToolpath.js";
import { useTwinPlayback, prefersReducedMotion } from "./useTwinPlayback.js";
import { useTwinJobStream } from "./useTwinJobStream.js";
import {
  formatTwinClock,
  isLiveTwinSource,
  resolveTwinLiveProgress,
  resolveTwinSheetWorkspace,
} from "./twinSheetState.js";
import "./TwinSheet.css";

// 严格懒加载三维代码：未打开弹层前不下载 Three.js 与场景构建分片
const LazyTwinCanvas = lazy(() => import("./TwinCanvas.jsx"));

const VIEW_OPTIONS = [
  { value: "machine", label: "看机器" },
  { value: "art", label: "看图案" },
];

function TwinSheetContent({
  onClose,
  source,
  title,
  initialView,
  machineLimits,
  connectionStatus,
  stale,
  layer = "sheet",
}) {
  const { theme } = useTheme();
  const [view, setView] = useState(initialView === "art" ? "art" : "machine");
  const containerRef = useRef(null);

  const workflowId = String(source?.workflow_id || "").trim();
  const sourceInitialStatus = source?.status || "preview_ready";
  const sourceInitialSendResult = source?.send_result || null;
  const sourceStartsLive = isLiveTwinSource(source, sourceInitialStatus, sourceInitialSendResult);

  // 1. 按传入 source 加载真实刀路（绝不自动猜任务或回退演示刀路）
  const {
    toolpath,
    status: loadStatus,
    loading,
    error,
    errorKind,
    retry,
  } = useTwinToolpath(source, {
    enabled: true,
    preserveOnError: false,
  });

  // 2. 在刻任务实时跟随（流式 SSE + 1s 轮询降级，读不到进度显式置位 progressUnknown）
  const jobStream = useTwinJobStream({
    workflowId,
    enabled: Boolean(workflowId && sourceStartsLive && !source?.disableLiveStream),
    initialStatus: sourceInitialStatus,
    initialSendResult: sourceInitialSendResult,
    getConnectionStatus: () => connectionStatus,
  });

  const liveActive = isLiveTwinSource(source, jobStream.status, jobStream.sendResult);
  const liveProgress = useMemo(
    () =>
      resolveTwinLiveProgress({
        toolpath,
        sendResult: jobStream.sendResult,
        telemetry: jobStream.telemetry,
        progressUnknown: jobStream.progressUnknown || Boolean(source?.progressUnknown),
      }),
    [toolpath, jobStream.sendResult, jobStream.telemetry, jobStream.progressUnknown, source?.progressUnknown],
  );

  // 3. 播放控制：系统开启“减少动态效果”时不自动播放；未开启时预览加载后自动播放，急停时立即暂停
  const hasExplicitProgress = typeof source?.initialProgress === "number" && Number.isFinite(source.initialProgress);
  const initialProgressVal = hasExplicitProgress
    ? Math.min(1, Math.max(0, source.initialProgress))
    : prefersReducedMotion()
      ? 1
      : 0;
  const shouldAutoPlay = !liveActive && !prefersReducedMotion() && source?.autoPlay !== false;

  const {
    playing: playbackPlaying,
    progress: playbackProgress,
    progressRef: playbackProgressRef,
    pause: pausePlayback,
    toggle: togglePlayback,
    seek: seekPlayback,
    reset: resetPlayback,
    playback: stagePlayback,
  } = useTwinPlayback({
    toolpath,
    enabled: Boolean(toolpath && !liveActive),
    initialPlaying: shouldAutoPlay,
    initialProgress: initialProgressVal,
    loop: false,
    respectReducedMotion: true,
  });

  // 新刀路就绪时按偏好重置起始位置（不因切主题重置）
  const lastToolpathRef = useRef(null);
  useEffect(() => {
    if (!toolpath || toolpath === lastToolpathRef.current) return;
    lastToolpathRef.current = toolpath;
    const reduced = prefersReducedMotion();
    const startProgress = hasExplicitProgress
      ? Math.min(1, Math.max(0, source.initialProgress))
      : reduced
        ? 1
        : 0;
    const autoPlayNow = !liveActive && !reduced && source?.autoPlay !== false;
    resetPlayback({ nextPlaying: autoPlayNow, nextProgress: startProgress });
  }, [toolpath, liveActive, hasExplicitProgress, source?.initialProgress, source?.autoPlay, resetPlayback]);

  // 急停按下：不关闭弹层，但立即停止推演播放
  useEffect(() => onEstopPressed(() => {
    pausePlayback();
  }), [pausePlayback]);

  // 4. 工作区与木板/刀路真实 1:1 几何计算（自动居中适配左下角和正中间/负坐标起点）
  const workspace = useMemo(
    () => resolveTwinSheetWorkspace(toolpath, source, machineLimits),
    [toolpath, source, machineLimits],
  );

  // 5. 计算当前激光头位姿
  const simPose = useMemo(
    () => (toolpath ? resolvePoseAtProgress(toolpath, playbackProgress) : null),
    [toolpath, playbackProgress],
  );

  const jobPose = useMemo(() => {
    if (!toolpath) return null;
    if (liveProgress.known && liveProgress.ratio != null && !jobStream.sendResult?.lines_sent) {
      return resolvePoseAtProgress(toolpath, liveProgress.ratio);
    }
    const sentLines = jobStream.sendResult?.lines_sent ?? 0;
    return resolvePoseAtLine(toolpath, sentLines);
  }, [toolpath, jobStream.sendResult, liveProgress.known, liveProgress.ratio]);

  const activePose = useMemo(
    () =>
      resolveTwinHeadPose({
        driveMode: liveActive ? "job" : "sim",
        simPose,
        jobPose,
        telemetry: jobStream.telemetry,
        jobRunning: liveActive,
      }),
    [liveActive, simPose, jobPose, jobStream.telemetry],
  );

  // 6. 键盘控制：空格播放/暂停，左右方向键拖进度，Home/End 跳首尾
  const handleKeyDown = useCallback((event) => {
    if (event.isComposing || event.keyCode === 229) return;
    if (!toolpath || liveActive) return;
    const target = event.target;
    const tag = target?.tagName?.toUpperCase?.() || "";
    const inTextField = tag === "INPUT" && target.type !== "range";
    if (inTextField || tag === "TEXTAREA" || tag === "SELECT") return;
    const inRadiogroup = Boolean(target?.closest?.('[role="radiogroup"]'));
    const inRange = tag === "INPUT" && target.type === "range";

    if (event.key === " " || event.code === "Space") {
      // 焦点已在普通按钮上时交给原生点击，避免空格触发两次切换
      if (tag === "BUTTON") return;
      event.preventDefault();
      togglePlayback();
      return;
    }

    if (inRadiogroup || inRange) return;

    const delta = event.shiftKey ? 0.01 : 0.05;
    if (event.key === "ArrowRight") {
      event.preventDefault();
      seekPlayback(playbackProgressRef.current + delta);
    } else if (event.key === "ArrowLeft") {
      event.preventDefault();
      seekPlayback(playbackProgressRef.current - delta);
    } else if (event.key === "Home") {
      event.preventDefault();
      seekPlayback(0);
    } else if (event.key === "End") {
      event.preventDefault();
      seekPlayback(1);
    }
  }, [toolpath, liveActive, togglePlayback, seekPlayback, playbackProgressRef]);

  const canControlPlayback = Boolean(toolpath && loadStatus === "ready" && !liveActive);
  const progressValue = canControlPlayback ? Math.round((playbackProgress || 0) * 1000) : 0;
  const elapsedSeconds = toolpath
    ? (activePose?.elapsedSeconds ?? (toolpath.estimatedSeconds || 0) * (playbackProgress || 0))
    : null;
  const elapsedText = canControlPlayback ? formatTwinClock(elapsedSeconds) : "--:--";
  const totalText = canControlPlayback ? formatTwinClock(toolpath?.estimatedSeconds) : "--:--";
  const stageDisabled = !toolpath || loadStatus !== "ready";

  const renderStageContent = () => {
    if (loading || loadStatus === "loading") {
      return (
        <div className="m-twin-state" data-testid="twin-state-loading">
          <Spinner label="正在读取雕刻路线…" />
        </div>
      );
    }
    if (loadStatus === "too_large" || errorKind === "too_large") {
      return (
        <div className="m-twin-state" data-testid="twin-state-too-large">
          <Empty
            icon={<FileWarning aria-hidden="true" />}
            title="路线太大，暂不支持立体查看"
            detail={error || "这份雕刻路线超出浏览器三维显示上限，但不影响正常雕刻。"}
          />
        </div>
      );
    }
    if (loadStatus === "error") {
      return (
        <div className="m-twin-state" data-testid="twin-state-error">
          <Empty
            icon={<AlertTriangle aria-hidden="true" />}
            title="暂时读不到雕刻路线"
            detail={error || "请稍后重试，或重新生成一次预览。"}
            actions={
              <Button variant="sec" size="sm" onClick={retry}>
                重试
              </Button>
            }
          />
        </div>
      );
    }
    if (!toolpath || loadStatus === "empty") {
      return (
        <div className="m-twin-state" data-testid="twin-state-empty">
          <Empty
            icon={<Box aria-hidden="true" />}
            title="还没有雕刻路线"
            detail="先输入内容或选好图案，生成预览后就能在这里立体查看。"
          />
        </div>
      );
    }

    return (
      <Suspense
        fallback={
          <div className="m-twin-state" data-testid="twin-state-loading">
            <Spinner label="正在准备三维视图…" />
          </div>
        }
      >
        <LazyTwinCanvas
          workspace={workspace}
          toolpath={toolpath}
          pose={activePose}
          playback={liveActive ? null : stagePlayback}
          view={view}
          theme={theme}
        />
      </Suspense>
    );
  };

  return (
    <Sheet
      open
      onClose={onClose}
      title={title || "立体看看"}
      size="lg"
      layer={layer}
      closeLabel="完成"
      headerRight={null}
      abandonOnEstop={false}
      className="m-twin-sheet"
      bodyClassName="m-twin-sheet-body"
      data-testid="twin-sheet"
      data-twin-origin={workspace.originKind}
      data-twin-live={liveActive ? "true" : "false"}
      onKeyDown={handleKeyDown}
    >
      <div ref={containerRef} className="m-twin-layout">
        <div
          className="m-twin-stage"
          data-testid="twin-stage-box"
          data-twin-status={loadStatus}
        >
          {renderStageContent()}
          {stale && loadStatus === "ready" ? (
            <div className="m-twin-stale-badge">
              <Pill tone="warn">这是上一版预览</Pill>
            </div>
          ) : null}
        </div>

        <div className="m-twin-controls" data-testid="twin-controls">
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
      </div>
    </Sheet>
  );
}

/**
 * 随处可开的「立体看看」弹层（严格懒加载三维代码，关闭时彻底卸载释放资源）。
 *
 * @param {object} props
 * @param {boolean} props.open 是否打开弹层；为 false 时不下载三维分片也不发网络请求
 * @param {(reason?: string) => void} props.onClose 关闭回调
 * @param {object|null} props.source 一条预览记录或在途任务（或内联 gcodeText / toolpath），绝不自己猜任务
 * @param {string=} props.title 标题，默认“立体看看”
 * @param {"machine"|"art"=} props.initialView 初始视角，默认“machine”（看机器）
 * @param {object|null=} props.machineLimits 可选机器行程上限
 * @param {object|null=} props.connectionStatus 可选当前连接状态（实时在刻防串台用）
 * @param {boolean=} props.stale 是否为上一版过期预览
 */
export function TwinSheet({
  open = false,
  onClose = null,
  source = null,
  title = "立体看看",
  initialView = "machine",
  machineLimits = null,
  connectionStatus = null,
  stale = false,
  layer = "sheet",
}) {
  if (!open) return null;
  return (
    <TwinSheetContent
      onClose={onClose}
      source={source}
      title={title}
      initialView={initialView}
      machineLimits={machineLimits}
      connectionStatus={connectionStatus}
      stale={stale}
      layer={layer}
    />
  );
}
