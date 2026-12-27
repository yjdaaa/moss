import React from "react";

const CAT_PATH =
  "M150 128 L158 70 L196 100 Q210 96 224 100 L262 70 L270 128 Q286 158 276 190 Q262 236 210 238 Q158 236 144 190 Q134 158 150 128 Z";

function OutlineSvg() {
  return (
    <svg viewBox="95 25 230 230" preserveAspectRatio="xMidYMid meet" aria-hidden="true">
      <path
        d={CAT_PATH}
        fill="none"
        stroke="var(--m-samp-ink)"
        strokeWidth="7"
        strokeLinejoin="round"
      />
      <circle cx="184" cy="160" r="7" fill="var(--m-samp-ink)" />
      <circle cx="236" cy="160" r="7" fill="var(--m-samp-ink)" />
      <path d="M203 180 L217 180 L210 188 Z" fill="var(--m-samp-ink)" />
      <path
        d="M210 188 Q202 202 190 198 M210 188 Q218 202 230 198 M168 182 L126 174 M168 190 L128 196 M252 182 L294 174 M252 190 L292 196"
        fill="none"
        stroke="var(--m-samp-ink)"
        strokeWidth="5"
        strokeLinecap="round"
      />
    </svg>
  );
}

function RasterSvg() {
  return (
    <svg viewBox="95 25 230 230" preserveAspectRatio="xMidYMid meet" aria-hidden="true">
      <path d={CAT_PATH} fill="var(--m-samp-ink)" />
      <circle cx="184" cy="160" r="7" fill="var(--m-samp-eye)" />
      <circle cx="236" cy="160" r="7" fill="var(--m-samp-eye)" />
    </svg>
  );
}

function PhotoSvg() {
  return (
    <svg viewBox="20 10 380 270" preserveAspectRatio="xMidYMid meet" aria-hidden="true">
      <path
        d="M20 250 L120 120 L170 175 L250 80 L400 250 Z"
        fill="var(--m-samp-photo-mid)"
        opacity="0.78"
      />
      <path
        d="M20 250 L140 170 L220 215 L310 150 L400 250 Z"
        fill="var(--m-samp-photo-deep)"
        opacity="0.74"
      />
      <circle cx="330" cy="80" r="24" fill="var(--m-samp-photo-mid)" opacity="0.48" />
    </svg>
  );
}

function CutSvg() {
  return (
    <svg viewBox="95 25 230 230" preserveAspectRatio="xMidYMid meet" aria-hidden="true">
      {/* 切掉的圆洞：透出下方较深底面，顶部弧形内影表现板材厚度，外圈切口焦边 */}
      <circle cx="210" cy="140" r="88" fill="var(--m-samp-hole-bg)" />
      <path
        d="M128 134 A84 84 0 0 1 292 134"
        fill="none"
        stroke="var(--m-samp-hole-sh)"
        strokeWidth="11"
        strokeLinecap="round"
      />
      <circle
        cx="210"
        cy="140"
        r="88"
        fill="none"
        stroke="var(--m-samp-cut)"
        strokeWidth="5.5"
      />
    </svg>
  );
}

/**
 * 刻在材料表面的内联 SVG 样例图（描边 / 涂满 / 照片 / 切断）。
 * - 根据材质深浅自动选用深色或浅色刻痕；
 * - 无材质图的用户自加材料改用中性板面渐变，不强行贴木纹。
 */
export function MaterialUseSample({ mode = "raster", look }) {
  const isCut = mode === "cut";
  const hasTexture = Boolean(look?.hasTexture && look?.texture);
  const darkSurface = Boolean(look?.darkSurface);

  const style = hasTexture
    ? {
        backgroundImage: `url(${look.texture})`,
        "--m-samp-ink": look.ink,
        "--m-samp-eye": look.eye,
        "--m-samp-photo-mid": look.photoMid,
        "--m-samp-photo-deep": look.photoDeep,
        "--m-samp-cut": look.cutStroke,
      }
    : undefined;

  const classes = [
    "m-matd-sample",
    hasTexture ? "has-tex" : "is-custom",
    darkSurface && "is-dark-surface",
    isCut && "is-cut",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <span
      className={classes}
      style={style}
      aria-hidden="true"
      data-sample-mode={mode}
      data-sample-texture={hasTexture ? look.kind : "none"}
    >
      {mode === "outline" ? (
        <OutlineSvg />
      ) : mode === "photo" ? (
        <PhotoSvg />
      ) : mode === "cut" ? (
        <CutSvg />
      ) : (
        <RasterSvg />
      )}
    </span>
  );
}
