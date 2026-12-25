import React, { useEffect, useState } from "react";
import { FileCode, Image as ImageIcon, PenTool, Type } from "lucide-react";
import { fetchPreviewBlobUrl } from "../../api/client.js";
import { materialLook } from "../../materials/materialLook.js";

const SOURCE_ICONS = Object.freeze({
  text: Type,
  image: ImageIcon,
  draw: PenTool,
  gcode: FileCode,
});

/**
 * 作品封面方块：
 * - 材料底图来自 `materials/materialLook.js`；
 * - 缩略图一律经 `fetchPreviewBlobUrl`（带桌面会话 / Bearer 鉴权）加载并及时释放 ObjectURL；
 * - 加载失败或无图时不回退无鉴权直链，稳定展示材料底图 + 类型占位。
 */
export function WorkCover({
  thumbPath = "",
  material = "",
  name = "",
  sourceType = "text",
  badge = null,
  className = "",
}) {
  const look = materialLook(material);
  const [blobUrl, setBlobUrl] = useState("");
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let alive = true;
    let ownedUrl = "";
    setFailed(false);
    if (!thumbPath) {
      setBlobUrl("");
      return undefined;
    }
    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
    void fetchPreviewBlobUrl(thumbPath, { signal: controller?.signal }).then((url) => {
      if (!alive) {
        if (url) URL.revokeObjectURL(url);
        return;
      }
      if (!url) {
        setBlobUrl("");
        setFailed(true);
        return;
      }
      ownedUrl = url;
      setBlobUrl(url);
    });
    return () => {
      alive = false;
      controller?.abort();
      if (ownedUrl) URL.revokeObjectURL(ownedUrl);
    };
  }, [thumbPath]);

  const isDarkSurface = look.blend === "normal";
  const FallbackIcon = SOURCE_ICONS[sourceType] || Type;

  return (
    <span
      className={`m-cover${className ? ` ${className}` : ""}`}
      style={{ backgroundImage: `url("${look.texture}")` }}
      data-material-kind={look.kind}
    >
      {blobUrl && !failed ? (
        <img
          src={blobUrl}
          alt=""
          className={`m-cover-art${isDarkSurface ? " is-dark-surface" : " is-multiply"}`}
          draggable="false"
          onError={() => {
            setFailed(true);
            setBlobUrl("");
          }}
        />
      ) : (
        <span className={`m-cover-fallback${isDarkSurface ? " is-light-ink" : ""}`} aria-hidden="true">
          <FallbackIcon />
          {name ? <span className="m-cover-fallback-text">{name}</span> : null}
        </span>
      )}
      {badge ? <span className="m-cover-badge">{badge}</span> : null}
    </span>
  );
}
