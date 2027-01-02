import React from "react";
import "./requests.css";

function powerTone(pct) {
  if (pct >= 80) return "high";
  if (pct >= 50) return "mid";
  return "low";
}

export function RequestDetails({ prefix, workflow = true, details, previewUrl, summary, target, children }) {
  const pct = typeof details?.powerPercent === "number" ? Math.round(details.powerPercent) : null;
  const powerLabel = details?.power ? `功率 ${details.power}` : null;
  const powerTitle = details?.powerRaw
    ? `功率 ${details.power}（原始 ${details.powerRaw}）`
    : details?.power || undefined;
  return (
    <>
      {workflow && (
        <div
          className="m-request-picture"
          data-testid={`${prefix}-picture`}
          data-invert={Boolean(details?.previewInvert)}
          data-has-preview={Boolean(previewUrl)}
        >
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
          <dd className="m-num">{[details?.size, details?.duration].filter(Boolean).join(" · ") || "未知"}</dd>
          <dt>参数</dt>
          <dd className="m-num">
            {details?.layers?.length ? (
              <div id={`${prefix}-layers`}>
                {details.layers.map(row => (
                  <div key={row.index} className="m-request-layer" data-layer-kind={row.kind} data-cut={row.isCut}>
                    <b>{row.index}. {row.label} {row.isCut ? "切穿" : ""}</b> {row.craftLabel}
                    <div>{row.paramsText}</div>
                  </div>
                ))}
              </div>
            ) : (
              <div className="m-request-params" title={powerTitle}>
                <span>{[powerLabel, details?.feed, details?.passes].filter(Boolean).join(" · ") || "未知"}</span>
                {pct !== null && (
                  <span className="m-power-meter" data-tone={powerTone(pct)} role="img" aria-label={`功率 ${pct}%`}>
                    <span className="m-power-meter-fill" style={{ width: `${Math.max(4, Math.min(100, pct))}%` }} />
                  </span>
                )}
              </div>
            )}
          </dd>
        </>}
        <dt>目标设备</dt><dd>{target}</dd>
        {children}
      </dl>
    </>
  );
}
