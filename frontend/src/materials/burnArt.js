import { apiFetch, previewResourcePath } from "../api/client.js";
import { materialKind } from "./materialKind.js";

/**
 * 10 种材料的真实烧灼 / 打标色板（浅烧/边缘 → 深烧/线芯）：
 * - 木、竹、软木、纸、皮革、不锈钢用 multiply 透出真实材质纹理；
 * - 阳极氧化铝打掉黑氧化层露出浅银白，亚克力表面蚀刻呈磨砂白（附 1px 淡冰灰凹蚀对比，浅底高光下也清晰）。
 */
const BURN_PALETTES = Object.freeze({
  basswood: Object.freeze({ light: [132, 80, 34], dark: [52, 26, 9], blend: "multiply", opacity: 0.94 }),
  walnut: Object.freeze({ light: [74, 42, 20], dark: [24, 11, 5], blend: "multiply", opacity: 0.96 }),
  bamboo: Object.freeze({ light: [128, 76, 30], dark: [50, 24, 8], blend: "multiply", opacity: 0.94 }),
  cherry: Object.freeze({ light: [112, 56, 24], dark: [44, 18, 7], blend: "multiply", opacity: 0.94 }),
  cork: Object.freeze({ light: [96, 54, 24], dark: [36, 17, 7], blend: "multiply", opacity: 0.95 }),
  cardboard: Object.freeze({ light: [118, 76, 36], dark: [52, 30, 12], blend: "multiply", opacity: 0.94 }),
  leather: Object.freeze({ light: [86, 42, 16], dark: [30, 12, 4], blend: "multiply", opacity: 0.96 }),
  steel: Object.freeze({ light: [90, 96, 106], dark: [32, 36, 42], blend: "multiply", opacity: 0.94 }),
  anodized: Object.freeze({ light: [214, 222, 232], dark: [244, 247, 252], blend: "normal", opacity: 0.96 }),
  acrylic: Object.freeze({
    light: [244, 249, 255],
    dark: [255, 255, 255],
    blend: "normal",
    opacity: 0.95,
    frostShadow: [78, 106, 130, 0.34],
  }),
});

// 后端 preview_outline_rgba_with_options 的三层像素：线芯 a=255、主光束 a=220、外围青色光晕 a=90。
// 压掉 a<=100 可彻底消除发光虚边，并让裁切边界精准贴合出光路径外框。
const GLOW_ALPHA_CUTOFF = 100;
const FALLBACK_ALPHA_CUTOFF = 8;
const WHITE_NOISE_CUTOFF = 0.025;

export function burnPaletteFor(material = "", explicitKind = "") {
  const kind = explicitKind && BURN_PALETTES[explicitKind] ? explicitKind : materialKind(material);
  return { kind, ...(BURN_PALETTES[kind] || BURN_PALETTES.basswood) };
}

/**
 * 纯像素烧灼图处理器（无 DOM 依赖，便于单测）：
 * - 透明图（含 alpha < 128 的像素）：按不透明度取墨迹、压掉外围发光晕（a <= 100），
 *   按材料双色阶重新上色，并默认裁切到有效墨迹边界；
 * - 不透明图（如照片涂满、文字转图片、画板光栅与多图层彩色合成图）：按深浅与色度取墨迹，
 *   白底变透明、保留完整灰阶细节，不裁切以保持原始物理幅面；多图层红/蓝线同样转为材料烧灼色
 *   （红色切割线略深于蓝色雕刻线）。
 */
export function processBurnPixels(
  rgba,
  width,
  height,
  { material = "", kind = "", cropTransparent = true } = {},
) {
  const w = Math.max(0, Math.trunc(Number(width) || 0));
  const h = Math.max(0, Math.trunc(Number(height) || 0));
  const palette = burnPaletteFor(material, kind);
  if (!rgba || w === 0 || h === 0 || rgba.length < w * h * 4) {
    return {
      data: new Uint8ClampedArray(0),
      width: 0,
      height: 0,
      sourceWidth: w,
      sourceHeight: h,
      isTransparent: false,
      empty: true,
      bounds: null,
      blend: palette.blend,
      kind: palette.kind,
    };
  }

  const total = w * h;
  let hasTransparentBg = false;
  let maxAlpha = 0;
  let hasAboveGlowCutoff = false;
  for (let i = 0; i < total; i += 1) {
    const a = rgba[i * 4 + 3];
    if (a < 128) hasTransparentBg = true;
    if (a > maxAlpha) maxAlpha = a;
    if (a > GLOW_ALPHA_CUTOFF) hasAboveGlowCutoff = true;
  }

  const { light, dark, opacity, frostShadow } = palette;
  const dr = dark[0] - light[0];
  const dg = dark[1] - light[1];
  const db = dark[2] - light[2];

  if (hasTransparentBg) {
    if (maxAlpha <= FALLBACK_ALPHA_CUTOFF) {
      return {
        data: new Uint8ClampedArray(0),
        width: 0,
        height: 0,
        sourceWidth: w,
        sourceHeight: h,
        isTransparent: true,
        empty: true,
        bounds: null,
        blend: palette.blend,
        kind: palette.kind,
      };
    }

    const cutoff = hasAboveGlowCutoff ? GLOW_ALPHA_CUTOFF : FALLBACK_ALPHA_CUTOFF;
    const denom = 255 - cutoff;
    let minX = w;
    let minY = h;
    let maxX = -1;
    let maxY = -1;

    for (let y = 0; y < h; y += 1) {
      const rowOff = y * w;
      for (let x = 0; x < w; x += 1) {
        if (rgba[(rowOff + x) * 4 + 3] > cutoff) {
          if (x < minX) minX = x;
          if (x > maxX) maxX = x;
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
        }
      }
    }

    if (maxX < minX || maxY < minY) {
      return {
        data: new Uint8ClampedArray(0),
        width: 0,
        height: 0,
        sourceWidth: w,
        sourceHeight: h,
        isTransparent: true,
        empty: true,
        bounds: null,
        blend: palette.blend,
        kind: palette.kind,
      };
    }

    const cropX = cropTransparent ? minX : 0;
    const cropY = cropTransparent ? minY : 0;
    const outW = cropTransparent ? maxX - minX + 1 : w;
    const outH = cropTransparent ? maxY - minY + 1 : h;
    const out = new Uint8ClampedArray(outW * outH * 4);
    const inkMap = frostShadow ? new Float32Array(outW * outH) : null;

    for (let oy = 0; oy < outH; oy += 1) {
      const srcRow = (cropY + oy) * w;
      const dstRow = oy * outW;
      for (let ox = 0; ox < outW; ox += 1) {
        const a = rgba[(srcRow + cropX + ox) * 4 + 3];
        if (a <= cutoff) continue;
        const t = Math.pow((a - cutoff) / denom, 0.72);
        const dstOff = (dstRow + ox) * 4;
        out[dstOff] = Math.round(light[0] + dr * t);
        out[dstOff + 1] = Math.round(light[1] + dg * t);
        out[dstOff + 2] = Math.round(light[2] + db * t);
        out[dstOff + 3] = Math.round(Math.min(1, t * opacity) * 255);
        if (inkMap) inkMap[dstRow + ox] = t;
      }
    }

    if (frostShadow && inkMap) {
      applyAcrylicFrostShadow(out, inkMap, outW, outH, frostShadow);
    }

    return {
      data: out,
      width: outW,
      height: outH,
      sourceWidth: w,
      sourceHeight: h,
      isTransparent: true,
      empty: false,
      bounds: { minX, minY, maxX, maxY },
      blend: palette.blend,
      kind: palette.kind,
    };
  }

  // 不透明图：按亮度 + 彩色色度取墨迹，白底转透明，保留完整灰阶且不裁切
  const out = new Uint8ClampedArray(total * 4);
  const inkMap = frostShadow ? new Float32Array(total) : null;
  let minX = w;
  let minY = h;
  let maxX = -1;
  let maxY = -1;

  for (let y = 0; y < h; y += 1) {
    const rowOff = y * w;
    for (let x = 0; x < w; x += 1) {
      const idx = rowOff + x;
      const off = idx * 4;
      const r = rgba[off];
      const g = rgba[off + 1];
      const b = rgba[off + 2];
      const luma = (0.299 * r + 0.587 * g + 0.114 * b) / 255;
      const maxC = r > g ? (r > b ? r : b) : (g > b ? g : b);
      const minC = r < g ? (r < b ? r : b) : (g < b ? g : b);
      const chroma = maxC - minC;

      let ink = 1 - luma;
      if (chroma > 36) {
        const satInk = 1 - minC / 255;
        ink = Math.max(ink, satInk * 0.92);
        if (r - Math.max(g, b) > 70) {
          ink = Math.min(1, ink * 1.18);
        }
      }
      if (ink < WHITE_NOISE_CUTOFF) continue;

      const t = Math.min(1, (ink - WHITE_NOISE_CUTOFF) / (1 - WHITE_NOISE_CUTOFF));
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;

      out[off] = Math.round(light[0] + dr * t);
      out[off + 1] = Math.round(light[1] + dg * t);
      out[off + 2] = Math.round(light[2] + db * t);
      out[off + 3] = Math.round(Math.min(1, t * opacity) * 255);
      if (inkMap) inkMap[idx] = t;
    }
  }

  if (frostShadow && inkMap && maxX >= minX) {
    applyAcrylicFrostShadow(out, inkMap, w, h, frostShadow);
  }

  return {
    data: out,
    width: w,
    height: h,
    sourceWidth: w,
    sourceHeight: h,
    isTransparent: false,
    empty: maxX < minX,
    bounds: maxX >= minX ? { minX, minY, maxX, maxY } : null,
    blend: palette.blend,
    kind: palette.kind,
  };
}

/** 在不改变包围盒尺寸的前提下，为亚克力磨砂白蚀刻的右下 1px 空白像素叠一点冷灰凹槽微影。 */
function applyAcrylicFrostShadow(out, inkMap, w, h, shadow) {
  const [sr, sg, sb, sa] = shadow;
  for (let y = 1; y < h; y += 1) {
    const rowOff = y * w;
    const prevRow = (y - 1) * w;
    for (let x = 1; x < w; x += 1) {
      const idx = rowOff + x;
      if (inkMap[idx] > 0.15) continue;
      const topLeftInk = inkMap[prevRow + x - 1];
      if (topLeftInk <= 0.25) continue;
      const off = idx * 4;
      const alpha = Math.round(Math.min(1, topLeftInk * sa) * 255);
      if (alpha > out[off + 3]) {
        out[off] = sr;
        out[off + 1] = sg;
        out[off + 2] = sb;
        out[off + 3] = alpha;
      }
    }
  }
}

function isLocalDataSource(src) {
  return src.startsWith("blob:") || src.startsWith("data:");
}

function resolveAuthenticatedFetchUrl(source) {
  const text = String(source || "").trim();
  if (!text) return "";
  if (/^https?:\/\//i.test(text)) return text;
  return previewResourcePath(text);
}

async function decodeImageFromBlob(blob, signal) {
  if (signal?.aborted) return null;
  const isSvg = String(blob.type || "").toLowerCase().includes("svg");
  if (!isSvg && typeof createImageBitmap === "function") {
    try {
      const bitmap = await createImageBitmap(blob);
      if (signal?.aborted) {
        bitmap.close();
        return null;
      }
      return {
        drawable: bitmap,
        width: bitmap.width,
        height: bitmap.height,
        release: () => bitmap.close(),
      };
    } catch {
      // SVG 或不支持 createImageBitmap 的位图平滑回退到 Image 解码
    }
  }
  return decodeImageFromUrl(URL.createObjectURL(blob), { signal, revokeAfter: true });
}

function decodeImageFromUrl(url, { signal, revokeAfter = false } = {}) {
  return new Promise((resolve) => {
    if (!url || signal?.aborted || typeof Image === "undefined") {
      if (revokeAfter && url) URL.revokeObjectURL(url);
      resolve(null);
      return;
    }
    const img = new Image();
    img.decoding = "async";
    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      signal?.removeEventListener?.("abort", onAbort);
      if (revokeAfter) URL.revokeObjectURL(url);
      resolve(result);
    };
    const onAbort = () => finish(null);
    signal?.addEventListener?.("abort", onAbort, { once: true });
    img.onload = () => {
      const w = img.naturalWidth || img.width || 0;
      const h = img.naturalHeight || img.height || 0;
      finish(w > 0 && h > 0 ? { drawable: img, width: w, height: h, release: () => {} } : null);
    };
    img.onerror = () => finish(null);
    img.src = url;
  });
}

/** 经现有鉴权（`apiFetch`）加载预览图并提取缩放到 `maxSize` 以内的 RGBA 像素数组。 */
export async function loadSourceRgba(source, { signal, maxSize = 1024 } = {}) {
  const src = String(source || "").trim();
  if (!src || typeof document === "undefined") return null;

  let decoded = null;
  if (isLocalDataSource(src)) {
    decoded = await decodeImageFromUrl(src, { signal, revokeAfter: false });
  } else {
    const fetchUrl = resolveAuthenticatedFetchUrl(src);
    if (!fetchUrl) return null;
    const response = await apiFetch(fetchUrl, { signal });
    if (signal?.aborted || !response.ok) return null;
    const blob = await response.blob();
    if (signal?.aborted) return null;
    decoded = await decodeImageFromBlob(blob, signal);
  }

  if (!decoded || signal?.aborted) {
    decoded?.release?.();
    return null;
  }

  const limit = Math.max(64, Math.trunc(Number(maxSize) || 1024));
  const scale = Math.min(1, limit / Math.max(decoded.width, decoded.height));
  const targetW = Math.max(1, Math.round(decoded.width * scale));
  const targetH = Math.max(1, Math.round(decoded.height * scale));
  const canvas = document.createElement("canvas");
  canvas.width = targetW;
  canvas.height = targetH;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  try {
    if (!ctx) return null;
    ctx.clearRect(0, 0, targetW, targetH);
    ctx.drawImage(decoded.drawable, 0, 0, targetW, targetH);
    const imgData = ctx.getImageData(0, 0, targetW, targetH);
    return { rgba: imgData.data, width: targetW, height: targetH };
  } finally {
    decoded.release();
    canvas.width = 0;
    canvas.height = 0;
  }
}

/** 将处理后的烧灼图 RGBA 编码为 PNG ObjectURL；立即释放临时画布。 */
export function encodeRgbaToBlobUrl(result, signal) {
  return new Promise((resolve) => {
    if (signal?.aborted || !result || result.empty || result.width <= 0 || result.height <= 0 || typeof document === "undefined") {
      resolve("");
      return;
    }
    const canvas = document.createElement("canvas");
    canvas.width = result.width;
    canvas.height = result.height;
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      canvas.width = 0;
      canvas.height = 0;
      resolve("");
      return;
    }
    const imageData = new ImageData(new Uint8ClampedArray(result.data), result.width, result.height);
    ctx.putImageData(imageData, 0, 0);

    const cleanupCanvas = () => {
      canvas.width = 0;
      canvas.height = 0;
    };

    if (typeof canvas.toBlob === "function") {
      canvas.toBlob((blob) => {
        cleanupCanvas();
        if (signal?.aborted || !blob) {
          resolve("");
          return;
        }
        resolve(URL.createObjectURL(blob));
      }, "image/png");
      return;
    }

    const dataUrl = canvas.toDataURL("image/png");
    cleanupCanvas();
    resolve(signal?.aborted ? "" : dataUrl);
  });
}
