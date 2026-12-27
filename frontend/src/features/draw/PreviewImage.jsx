import React, { useEffect, useState } from "react";
import { fetchPreviewBlobUrl } from "../../api/client.js";
import { isRemoteMode, readAuthToken, resolveApiUrl } from "../../shared/api/authSession.js";
import "./PreviewImage.css";

// 创意画板预览图。原样搬自 pages/DrawPage.jsx（2026-11-16 按职责拆分）

// r49：`tone="dark"` 时按画板的深色底显示。矢量 / 轮廓刀路图本身是透明底青色发光线，原色显示；
// 只有光栅扫描的黑白位图（白底黑点）要 `invert` 反成黑底白点（反相会把发光线的白芯变黑、整体变暗）；
// r95 多图层合成预览（`layered=true`）是白底灰色位图 + 蓝色雕刻线 + 红色切割线，原色显示并附图例。
export function PreviewImage({
  title,
  url,
  stale = false,
  tone = "light",
  invert = false,
  layered = false,
  empty = "暂无",
}) {
  // 远程 App 或局域网配对浏览器下 <img> 直链不带配对 token，改为经鉴权取回 blob 再显示；
  // 本机回环直接用唯一文件名 URL（不再在 render 期拼 Date.now() 导致敲字时反复重拉闪烁）
  const needsAuthBlob = isRemoteMode() || Boolean(readAuthToken());
  const [blobUrl, setBlobUrl] = useState("");
  useEffect(() => {
    if (!needsAuthBlob || !url) {
      setBlobUrl("");
      return undefined;
    }
    let cancelled = false;
    let created = "";
    fetchPreviewBlobUrl(url).then((value) => {
      created = value;
      if (cancelled) {
        if (value) URL.revokeObjectURL(value);
      } else {
        setBlobUrl(value);
      }
    });
    return () => {
      cancelled = true;
      if (created) URL.revokeObjectURL(created);
    };
  }, [needsAuthBlob, url]);
  const src = needsAuthBlob ? blobUrl : (url ? resolveApiUrl(url) : "");
  return (
    <div
      className={`m-preview-box preview-box${stale ? " is-stale" : ""}${tone === "dark" ? " preview-box--dark" : ""}${
        tone === "dark" && invert ? " is-invert" : ""
      }`}
    >
      {title ? <div className="m-preview-title">{title}{stale && src ? "（旧图 · 需重新生成）" : ""}</div> : null}
      {src ? <img src={src} alt={title || "刀路预览"} /> : <div className="m-preview-empty">{empty}</div>}
      {layered && src ? (
        <div className="m-preview-legend" id="draw-preview-legend" aria-label="多图层刀路图例">
          <span className="m-preview-legend-item">
            <i className="m-preview-swatch is-image" aria-hidden="true" />
            <span>灰色：图片雕刻</span>
          </span>
          <span className="m-preview-legend-item">
            <i className="m-preview-swatch is-engrave" aria-hidden="true" />
            <span>蓝色：线条雕刻</span>
          </span>
          <span className="m-preview-legend-item">
            <i className="m-preview-swatch is-cut" aria-hidden="true" />
            <span>红色：切割</span>
          </span>
        </div>
      ) : null}
    </div>
  );
}
