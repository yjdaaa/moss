import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { computeStepTargetProgress } from "../../twinState.js";

/** 读取系统“减少动态效果”偏好（安全兼容无 matchMedia 环境）。 */
export function prefersReducedMotion(win = typeof window !== "undefined" ? window : null) {
  if (!win || typeof win.matchMedia !== "function") return false;
  return Boolean(win.matchMedia("(prefers-reduced-motion: reduce)").matches);
}

function clampProgress(value) {
  const num = Number(value);
  if (!Number.isFinite(num)) return 0;
  return Math.min(1, Math.max(0, num));
}

/**
 * 立体查看播放控制 hook：
 * - 3D 视口内 60fps 由 `progressRef` 驱动零 React 重渲，通过 `onProgressSync` 低频回写进度条；
 * - 拖动或暂停时先停播再同步 `progressRef` 与 state；
 * - 播完停在 1，到头再点播放从 0 重新开始；
 * - `respectReducedMotion` 开启且系统偏好减少动态效果时，默认不自动播放。
 */
export function useTwinPlayback({
  toolpath = null,
  enabled = true,
  initialPlaying = true,
  initialProgress = 0,
  loop: initialLoop = false,
  respectReducedMotion = false,
} = {}) {
  const reducedMotion = respectReducedMotion && prefersReducedMotion();
  const [playing, setPlaying] = useState(() => (reducedMotion ? false : Boolean(initialPlaying)));
  const playingRef = useRef(reducedMotion ? false : Boolean(initialPlaying));
  playingRef.current = playing;
  const [loop, setLoop] = useState(() => Boolean(initialLoop));
  const [progress, setProgress] = useState(() => clampProgress(initialProgress));
  const progressRef = useRef(clampProgress(initialProgress));

  const setProgressImmediate = useCallback((nextVal) => {
    const clamped = clampProgress(nextVal);
    progressRef.current = clamped;
    setProgress(clamped);
  }, []);

  const syncProgressFromStage = useCallback((nextVal) => {
    setProgress(clampProgress(nextVal));
  }, []);

  const handleFinished = useCallback(() => {
    progressRef.current = 1;
    setProgress(1);
    playingRef.current = false;
    setPlaying(false);
  }, []);

  const play = useCallback(() => {
    if (progressRef.current >= 1) {
      progressRef.current = 0;
      setProgress(0);
    }
    playingRef.current = true;
    setPlaying(true);
  }, []);

  const pause = useCallback(() => {
    playingRef.current = false;
    setPlaying(false);
    setProgress(clampProgress(progressRef.current));
  }, []);

  const toggle = useCallback(() => {
    if (playingRef.current) {
      playingRef.current = false;
      setPlaying(false);
      setProgress(clampProgress(progressRef.current));
      return;
    }
    if (progressRef.current >= 1) {
      progressRef.current = 0;
      setProgress(0);
    }
    playingRef.current = true;
    setPlaying(true);
  }, []);

  const seek = useCallback((nextVal) => {
    const clamped = clampProgress(nextVal);
    setPlaying(false);
    progressRef.current = clamped;
    setProgress(clamped);
  }, []);

  const reset = useCallback(({ nextPlaying = false, nextProgress = 0 } = {}) => {
    const clamped = clampProgress(nextProgress);
    progressRef.current = clamped;
    setProgress(clamped);
    setPlaying(Boolean(nextPlaying));
  }, []);

  const step = useCallback((delta) => {
    setPlaying(false);
    const ratio = computeStepTargetProgress(toolpath, progressRef.current, delta);
    const clamped = clampProgress(ratio);
    progressRef.current = clamped;
    setProgress(clamped);
    return clamped;
  }, [toolpath]);

  const toggleLoop = useCallback(() => {
    setLoop((prev) => {
      const next = !prev;
      if (next && enabled && !playing && progressRef.current >= 1) {
        progressRef.current = 0;
        setProgress(0);
        setPlaying(true);
      }
      return next;
    });
  }, [enabled, playing]);

  // 停用播放通道（如切到实时雕刻模式或关闭弹层）时同步最新进度
  useEffect(() => {
    if (!enabled) {
      setProgress(clampProgress(progressRef.current));
    }
  }, [enabled]);

  const playback = useMemo(
    () => ({
      active: Boolean(playing && enabled),
      loop: Boolean(loop),
      progressRef,
      onProgressSync: syncProgressFromStage,
      onFinished: handleFinished,
    }),
    [playing, enabled, loop, syncProgressFromStage, handleFinished],
  );

  return {
    playing,
    setPlaying,
    loop,
    setLoop,
    toggleLoop,
    progress,
    progressRef,
    setProgressImmediate,
    play,
    pause,
    toggle,
    seek,
    reset,
    step,
    playback,
    reducedMotion,
  };
}
