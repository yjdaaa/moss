import React from "react";
import { ProgressBar } from "../../ui/index.js";
import "./requests.css";

export function RequestDetails({ prefix, workflow = true, details, previewUrl, summary, target, children }) {
  return (
    <>
      {workflow && (
        <div className="m-request-picture" data-testid={`${prefix}-picture`} data-invert={Boolean(details?.previewInvert)}>
          {previewUrl ? <img src={previewUrl} alt="刀路预览" /> :
            <span>{!details ? "正在读取预览…" : "暂无预览图"}</span>}
        </div>
      )}
      <dl className="m-request-details">
        <dt>{workflow ? "刻什么" : "请求内容"}</dt>
        <dd>{details?.content || summary || "未知"}</dd>
        {workflow && <>
          <dt>材料</dt>
          <dd>{details?.material || "未知"}</dd>
          <dt>大小和时间</dt>
          <dd>{[details?.size, details?.duration].filter(Boolean).join(" · ") || "未知"}</dd>
          <dt>参数</dt>
          <dd>
            {details?.layers?.length ? (
              <div id={`${prefix}-layers`}>
                {details.layers.map(row => (
                  <div key={row.index} className="m-request-layer" data-layer-kind={row.kind} data-cut={row.isCut}>
                    <b>{row.index}. {row.label} {row.isCut ? "切穿" : ""}</b> {row.craftLabel}
                    <div>{row.paramsText}</div>
                  </div>
                ))}
              </div>
            ) : <>
              {[details?.power && `功率 ${details.power}`, details?.feed, details?.passes].filter(Boolean).join(" · ") || "未知"}
              {typeof details?.powerPercent === "number" &&
                <ProgressBar value={details.powerPercent} label={`功率 ${Math.round(details.powerPercent)}%`} />}
            </>}
          </dd>
        </>}
        <dt>目标设备</dt><dd>{target}</dd>
        {children}
      </dl>
    </>
  );
}
