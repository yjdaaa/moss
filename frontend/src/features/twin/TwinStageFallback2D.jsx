// WebGL 不可用时的 2D SVG 平面降级视图与轻量推演 rAF 循环。
import React, { useEffect, useMemo } from "react";
import { stagePalette } from "../../twin/stagePalette.js";

export function TwinStageFallback2D({
  toolpath,
  pose,
  playbackActive,
  playbackRef,
  toolpathRef,
  effectiveTheme,
  minimal,
  xMax,
  yMax,
  offsetX,
  offsetY,
  matWidth,
  matHeight,
  toolpathOffsetX,
  toolpathOffsetY,
  toolpathScaleX,
  toolpathScaleY,
}) {
  // WebGL 不可用降级为 2D SVG 时，补一条轻量 rAF 播放循环（~10Hz 同步进给位姿），避免离线推演卡死不动
  useEffect(() => {
    if (!playbackActive) return undefined;
    let rafId = 0;
    let lastTime = 0;
    let lastSyncAt = 0;
    const tick = (now) => {
      const pb = playbackRef.current;
      if (!pb?.active) return;
      if (!document.hidden) {
        const tp = toolpathRef.current;
        const totalDur = Math.max(0.05, Number(tp?.estimatedSeconds) || 0.05);
        const dt = lastTime > 0 ? Math.min(0.1, Math.max(0, (now - lastTime) / 1000)) : 0;
        lastTime = now;
        let nextProgress = (pb.progressRef?.current ?? 0) + dt / totalDur;
        let finished = false;
        if (nextProgress >= 1) {
          if (pb.loop) {
            nextProgress = 0;
          } else {
            nextProgress = 1;
            finished = true;
          }
        }
        if (pb.progressRef) pb.progressRef.current = nextProgress;
        if (finished) {
          pb.onProgressSync?.(1);
          pb.onFinished?.();
          return;
        }
        if (now - lastSyncAt >= 100) {
          lastSyncAt = now;
          pb.onProgressSync?.(nextProgress);
        }
      } else {
        lastTime = 0;
      }
      rafId = requestAnimationFrame(tick);
    };
    const onVis = () => {
      if (!document.hidden) lastTime = 0;
    };
    document.addEventListener("visibilitychange", onVis);
    rafId = requestAnimationFrame(tick);
    return () => {
      document.removeEventListener("visibilitychange", onVis);
      if (rafId) cancelAnimationFrame(rafId);
    };
  }, [playbackActive, toolpath, playbackRef, toolpathRef]);

  const fallbackPalette = stagePalette(effectiveTheme).fallback;
  const fallbackSegmentLines = useMemo(() => {
    if (toolpath?.raster) {
      const r = toolpath.raster;
      return (
        <rect
          x={toolpathOffsetX + r.originXMm * toolpathScaleX}
          y={yMax - (toolpathOffsetY + (r.originYMm + r.heightMm) * toolpathScaleY)}
          width={Math.max(0.5, r.widthMm * toolpathScaleX)}
          height={Math.max(0.5, r.heightMm * toolpathScaleY)}
          fill={fallbackPalette.rasterFill}
          stroke={fallbackPalette.rasterStroke}
          strokeWidth="0.9"
        />
      );
    }
    const MAX_SVG_LINES = 4000;
    if (toolpath?.packed?.count > 0) {
      const p = toolpath.packed;
      const stride = Math.max(1, Math.ceil(p.count / MAX_SVG_LINES));
      const nodes = [];
      for (let i = 0; i < p.count; i += stride) {
        const b6 = i * 6;
        const cut = (p.flagsU8[i] & 1) !== 0;
        if (minimal && !cut) continue;
        nodes.push(
          <line
            key={i}
            x1={toolpathOffsetX + p.endpoints[b6] * toolpathScaleX}
            y1={yMax - (toolpathOffsetY + p.endpoints[b6 + 1] * toolpathScaleY)}
            x2={toolpathOffsetX + p.endpoints[b6 + 3] * toolpathScaleX}
            y2={yMax - (toolpathOffsetY + p.endpoints[b6 + 4] * toolpathScaleY)}
            stroke={cut ? fallbackPalette.cutStroke : fallbackPalette.rapidStroke}
            strokeWidth={cut ? "1.1" : "0.5"}
          />,
        );
      }
      return nodes;
    }
    const segs = toolpath?.segments || [];
    const stride = Math.max(1, Math.ceil(segs.length / MAX_SVG_LINES));
    const nodes = [];
    for (let i = 0; i < segs.length; i += stride) {
      const seg = segs[i];
      if (minimal && !seg.laserOn) continue;
      nodes.push(
        <line
          key={seg.index}
          x1={toolpathOffsetX + seg.from.x * toolpathScaleX}
          y1={yMax - (toolpathOffsetY + seg.from.y * toolpathScaleY)}
          x2={toolpathOffsetX + seg.to.x * toolpathScaleX}
          y2={yMax - (toolpathOffsetY + seg.to.y * toolpathScaleY)}
          stroke={seg.laserOn ? fallbackPalette.cutStroke : fallbackPalette.rapidStroke}
          strokeWidth={seg.laserOn ? "1.1" : "0.5"}
        />,
      );
    }
    return nodes;
  }, [toolpath, toolpathOffsetX, toolpathOffsetY, toolpathScaleX, toolpathScaleY, yMax, minimal, fallbackPalette]);

  return (
    <div
      className="m-twin-fallback"
      role="region"
      aria-label="平面路线视图"
      data-testid={minimal ? "twin-webgl-fallback" : undefined}
    >
      <svg viewBox={`-12 -12 ${xMax + 24} ${yMax + 24}`} className="m-twin-fallback-svg">
        <rect
          x="0"
          y="0"
          width={xMax}
          height={yMax}
          rx="2"
          fill={fallbackPalette.bedFill}
          stroke={fallbackPalette.bedStroke}
          strokeWidth="1.2"
        />
        <rect
          x={offsetX}
          y={yMax - offsetY - matHeight}
          width={matWidth}
          height={matHeight}
          rx="1.2"
          fill={fallbackPalette.slabFill}
          stroke={fallbackPalette.slabStroke}
          strokeWidth="0.9"
        />
        {fallbackSegmentLines}
        {!minimal && (
          <line
            x1="0"
            y1={yMax - (toolpathOffsetY + (pose?.y || 0) * toolpathScaleY)}
            x2={xMax}
            y2={yMax - (toolpathOffsetY + (pose?.y || 0) * toolpathScaleY)}
            stroke={fallbackPalette.crosshair}
            strokeWidth="0.8"
          />
        )}
        <circle
          cx={toolpathOffsetX + (pose?.x || 0) * toolpathScaleX}
          cy={yMax - (toolpathOffsetY + (pose?.y || 0) * toolpathScaleY)}
          r="2.8"
          fill={pose?.laserOn ? fallbackPalette.headFire : fallbackPalette.headIdle}
        />
      </svg>
      <div className="m-twin-fallback-note" role="status">
        {minimal
          ? "当前浏览器不支持三维画面，已切换为平面路线图"
          : "当前环境未启用 WebGL，已自动切换为 2D 矢量孪生视图"}
      </div>
    </div>
  );
}
