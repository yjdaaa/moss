import React from "react";
import { FileCode, Image as ImageIcon, PenTool, Type } from "lucide-react";
import { useBurnArt } from "../../materials/useBurnArt.js";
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
 * - 缩略图一律经共用 `useBurnArt`（带桌面会话 / Bearer 鉴权）转为材料烧灼图并及时释放 ObjectURL；
 * - 加载失败或无图时不回退无鉴权直链，稳定展示材料底图 + 类型占位。
 */
export function WorkCover({
  thumbPath = "",
  material = "",
  name = "",
  sourceType = "text",
  badge = null,
  className = "",
  maxSize = 560,
  neutralWhenUnknown = false,
}) {
  const look = materialLook(material);
  const burn = useBurnArt({ source: thumbPath, material, maxSize });
  const hasArt = Boolean(burn.url && !burn.failed);
  const useNeutralBoard = Boolean(neutralWhenUnknown && !String(material || "").trim());
  const isLightInkSurface = !useNeutralBoard && look.blend === "normal";
  const FallbackIcon = SOURCE_ICONS[sourceType] || Type;

  return (
    <span
      className={`m-cover${useNeutralBoard && hasArt ? " is-neutral-board" : ""}${className ? ` ${className}` : ""}`}
      style={useNeutralBoard ? undefined : { backgroundImage: `url("${look.texture}")` }}
      data-material-kind={useNeutralBoard ? "unknown" : look.kind}
    >
      {hasArt ? (
        <img
          src={burn.url}
          alt=""
          className={`m-cover-art${burn.blend === "multiply" ? " is-multiply" : ""}`}
          draggable="false"
        />
      ) : (
        <span className={`m-cover-fallback${isLightInkSurface ? " is-light-ink" : ""}`} aria-hidden="true">
          <FallbackIcon />
          {name ? <span className="m-cover-fallback-text">{name}</span> : null}
        </span>
      )}
      {badge ? <span className="m-cover-badge">{badge}</span> : null}
    </span>
  );
}
