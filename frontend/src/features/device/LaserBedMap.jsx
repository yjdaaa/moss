import React, { useId } from "react";
import { resolveLaserBedView } from "./laserBedPosition.js";

/**
 * 雕刻机工作区与激光头位置图（纯只读展示，不可点击移动）：
 * - 只有真实行程和真实机器坐标齐全且落入工作区范围时才画蓝色十字落点；
 * - 否则只画工作区轮廓与文字坐标 / 位置未知，绝不猜测落点。
 */
export function LaserBedMap({ connectionStatus, connectionForm, hardware, homingEnabled }) {
  const gridId = useId();
  const view = resolveLaserBedView({ connectionStatus, connectionForm, hardware, homingEnabled });

  const vbW = 440;
  const vbH = 238;
  const maxBoxW = 246;
  const maxBoxH = 192;
  const ratio = view.hasTravel ? view.xTravel / view.yTravel : 1;
  let boxW = maxBoxH;
  let boxH = maxBoxH;
  if (ratio > 1) {
    boxW = Math.min(maxBoxW, maxBoxH * Math.min(ratio, 2.2));
    boxH = boxW / Math.min(ratio, 2.2);
  } else if (ratio < 1) {
    boxH = maxBoxH;
    boxW = Math.max(108, boxH * Math.max(ratio, 0.45));
  }
  const boxX = Math.round((vbW - boxW) / 2);
  const boxY = Math.round((vbH - boxH) / 2);
  const stepX = boxW / 10;
  const stepY = boxH / 10;

  let markerX = 0;
  let markerY = 0;
  let labelX = 0;
  let labelY = 0;
  let labelAnchor = "start";
  let lineEndX = 0;
  let lineEndY = 0;
  if (view.showMarker && view.marker) {
    markerX = boxX + view.marker.normX * boxW;
    markerY = boxY + (1 - view.marker.normY) * boxH;
    const placeLeft = view.marker.normX > 0.56;
    const placeDown = view.marker.normY > 0.72;
    lineEndX = placeLeft ? markerX - 34 : markerX + 34;
    lineEndY = placeDown ? markerY + 20 : markerY - 18;
    labelX = placeLeft ? lineEndX - 4 : lineEndX + 4;
    labelY = lineEndY + 4;
    labelAnchor = placeLeft ? "end" : "start";
  }

  const originX = view.origin ? boxX + view.origin.normX * boxW : 0;
  const originY = view.origin ? boxY + (1 - view.origin.normY) * boxH : 0;
  const originLeft = view.origin ? view.origin.normX < 0.5 : true;

  const ariaLabel = view.showMarker && view.marker
    ? `工作区位置图，${view.marker.label}，行程 ${view.xTravel} 乘 ${view.yTravel} 毫米`
    : `工作区位置图，${view.coordText || view.note}`;

  return (
    <div
      className="m-laser-bed-wrap"
      data-testid="laser-bed-map"
      data-bed-status={view.status}
      data-bed-has-marker={view.showMarker ? "true" : "false"}
    >
      <svg
        className="m-laser-bed-svg"
        viewBox={`0 0 ${vbW} ${vbH}`}
        role="img"
        aria-label={ariaLabel}
      >
        <defs>
          <pattern
            id={gridId}
            width={stepX}
            height={stepY}
            patternUnits="userSpaceOnUse"
            x={boxX}
            y={boxY}
          >
            <path
              d={`M ${stepX} 0 H 0 V ${stepY}`}
              fill="none"
              stroke="var(--m-line)"
              strokeWidth="1"
            />
          </pattern>
        </defs>
        <rect
          x={boxX}
          y={boxY}
          width={boxW}
          height={boxH}
          fill="var(--m-surface)"
        />
        <rect
          x={boxX}
          y={boxY}
          width={boxW}
          height={boxH}
          fill={`url(#${gridId})`}
          stroke="var(--m-line-2)"
          strokeWidth="1.5"
        />

        {view.hasTravel ? (
          <>
            <text
              x={boxX + boxW + 12}
              y={boxY + boxH / 2 + 4}
              className="m-laser-bed-axis"
            >
              {view.yTravel} mm
            </text>
            {view.xTravel !== view.yTravel ? (
              <text
                x={boxX + boxW / 2}
                y={boxY + boxH + 18}
                textAnchor="middle"
                className="m-laser-bed-axis"
              >
                {view.xTravel} mm
              </text>
            ) : null}
          </>
        ) : null}

        {view.origin ? (
          <g data-testid="laser-bed-origin">
            <circle cx={originX} cy={originY} r="4.5" fill="var(--m-green)" />
            <text x={originX + (originLeft ? -10 : 10)} y={originY + 16} textAnchor={originLeft ? "end" : "start"} className="m-laser-bed-axis">
              起点
            </text>
          </g>
        ) : null}

        {view.showMarker && view.marker ? (
          <g data-testid="laser-bed-marker">
            <g stroke="var(--m-bed-cross-stroke)" strokeWidth="2">
              <circle cx={markerX} cy={markerY} r="9" fill="var(--m-bed-cross-fill)" />
              <path d={`M ${markerX} ${markerY - 14} V ${markerY + 14} M ${markerX - 14} ${markerY} H ${markerX + 14}`} />
            </g>
            <path
              d={`M ${markerX + (labelAnchor === "end" ? -12 : 12)} ${markerY + (lineEndY > markerY ? 6 : -6)} L ${lineEndX} ${lineEndY}`}
              stroke="var(--m-faint)"
              strokeWidth="1"
            />
            <text
              x={labelX}
              y={labelY}
              textAnchor={labelAnchor}
              className="m-laser-bed-label"
            >
              {view.marker.label}
            </text>
          </g>
        ) : (
          <g data-testid="laser-bed-fallback-text">
            <text
              x={vbW / 2}
              y={view.coordText && view.note ? vbH / 2 - 4 : vbH / 2 + 4}
              textAnchor="middle"
              className="m-laser-bed-empty"
            >
              {view.coordText || view.note}
            </text>
            {view.coordText && view.note ? (
              <text
                x={vbW / 2}
                y={vbH / 2 + 18}
                textAnchor="middle"
                className="m-laser-bed-axis"
              >
                {view.note}
              </text>
            ) : null}
          </g>
        )}
      </svg>
      {view.showMarker ? (
        <p className="m-laser-bed-foot m-num">{[view.coordText, "按机器报的坐标画，解除报警后要先回零才准"].filter(Boolean).join(" · ")}</p>
      ) : null}
    </div>
  );
}
