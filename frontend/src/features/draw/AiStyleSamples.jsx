import React, { useId } from "react";
import photoSampleUrl from "./ai-photo-sample.webp";

const INK = "#2a1608";
const CAT_PATH =
  "M150 128 L158 70 L196 100 Q210 96 224 100 L262 70 L270 128 Q286 158 276 190 Q262 236 210 238 Q158 236 144 190 Q134 158 150 128 Z";

function CatFace() {
  return (
    <>
      <circle cx="184" cy="160" r="7" fill={INK} />
      <circle cx="236" cy="160" r="7" fill={INK} />
      <path d="M203 180 L217 180 L210 188 Z" fill={INK} />
      <path
        d="M210 188 Q202 202 190 198 M210 188 Q218 202 230 198 M168 182 L126 174 M168 190 L128 196 M252 182 L294 174 M252 190 L292 196"
        fill="none"
        stroke={INK}
        strokeWidth="5"
        strokeLinecap="round"
      />
    </>
  );
}

function LineArtSample() {
  return (
    <svg viewBox="60 20 300 250" aria-hidden="true">
      <path d={CAT_PATH} fill="none" stroke={INK} strokeWidth="7" strokeLinejoin="round" />
      <CatFace />
    </svg>
  );
}

function CutSilhouetteSample() {
  return (
    <svg viewBox="60 20 300 250" aria-hidden="true">
      <path d={CAT_PATH} fill={INK} />
      <circle cx="184" cy="160" r="7" fill="#ffffff" />
      <circle cx="236" cy="160" r="7" fill="#ffffff" />
    </svg>
  );
}

function StampSealSample() {
  return (
    <svg viewBox="60 20 300 250" aria-hidden="true">
      <circle cx="210" cy="146" r="116" fill="none" stroke={INK} strokeWidth="9" />
      <circle
        cx="210"
        cy="146"
        r="101"
        fill="none"
        stroke={INK}
        strokeWidth="3"
        strokeDasharray="2 8"
        strokeLinecap="round"
      />
      <g transform="translate(50 36) scale(0.76)">
        <path d={CAT_PATH} fill="none" stroke={INK} strokeWidth="7" strokeLinejoin="round" />
        <CatFace />
      </g>
    </svg>
  );
}

function WoodcutSample() {
  const rawId = useId();
  const patternId = `m-ai-woodcut-${rawId.replace(/[^a-zA-Z0-9_-]/g, "")}`;
  return (
    <svg viewBox="60 20 300 250" aria-hidden="true">
      <defs>
        <pattern
          id={patternId}
          width="9"
          height="9"
          patternUnits="userSpaceOnUse"
          patternTransform="rotate(45)"
        >
          <rect width="4.5" height="9" fill={INK} />
        </pattern>
      </defs>
      <path d={CAT_PATH} fill={`url(#${patternId})`} stroke={INK} strokeWidth="6" strokeLinejoin="round" />
      <path d="M168 168 Q210 236 252 168 Q236 140 210 142 Q184 140 168 168 Z" fill="#ffffff" />
      <CatFace />
      <path d="M66 250 H354 M80 262 H340" stroke={INK} strokeWidth="4" strokeLinecap="round" />
    </svg>
  );
}

function SimpleSvgSample() {
  return (
    <svg viewBox="60 20 300 250" aria-hidden="true">
      <g fill="none" stroke={INK} strokeWidth="5">
        <path d="M92 60 H328 L350 82 V206 L328 228 H92 L70 206 V82 Z" />
        <path d="M100 74 H320 L336 90 V198 L320 214 H100 L84 198 V90 Z" strokeWidth="2.5" />
        <path d="M130 116 L152 103 L174 116 V142 L152 155 L130 142 Z" />
      </g>
      <text
        x="246"
        y="146"
        textAnchor="middle"
        fontSize="46"
        fontWeight="700"
        fill={INK}
      >
        工坊
      </text>
      <text
        x="210"
        y="192"
        textAnchor="middle"
        fontSize="22"
        letterSpacing="5"
        fill={INK}
      >
        WORKSHOP 01
      </text>
    </svg>
  );
}

/** AI 生图六种工艺风格的样图渲染（5 种内联 SVG + 1 张裁自现有首页照片素材的灰阶图）。 */
export function AiStyleSample({ presetId }) {
  return (
    <span className="m-draw-ai-pic" aria-hidden="true" data-ai-style-sample={presetId}>
      {presetId === "line_art" ? (
        <LineArtSample />
      ) : presetId === "cut_silhouette" ? (
        <CutSilhouetteSample />
      ) : presetId === "stamp_seal" ? (
        <StampSealSample />
      ) : presetId === "woodcut" ? (
        <WoodcutSample />
      ) : presetId === "photo_engrave" ? (
        <img src={photoSampleUrl} alt="" />
      ) : (
        <SimpleSvgSample />
      )}
    </span>
  );
}
