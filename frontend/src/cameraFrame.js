import { dataUrlToBlob, isPngBytes } from "./cameraState.js";

/**
 * 计算应用水平镜像 / 旋转 180° 后像素坐标映射（纯函数，供单测验证与 Canvas 矩阵一致）。
 */
export function orientPixelCoords(x, y, width, height, { mirror = false, flip180 = false } = {}) {
  let nextX = x;
  let nextY = y;
  if (flip180) {
    nextX = width - 1 - nextX;
    nextY = height - 1 - nextY;
  }
  if (mirror) {
    nextX = width - 1 - nextX;
  }
  return { x: nextX, y: nextY };
}

/**
 * 将 `<video>` 或已解码 `Image` 按镜像 / 旋转 180° 绘制到离屏 Canvas。
 */
export function drawOrientedToCanvas(source, width, height, { mirror = false, flip180 = false } = {}) {
  const w = Math.round(Number(width) || 0);
  const h = Math.round(Number(height) || 0);
  if (w <= 0 || h <= 0) {
    throw new Error("当前画面尺寸无效，无法导出图片");
  }
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    throw new Error("浏览器画布上下文不可用，无法导出图片");
  }
  ctx.translate(w / 2, h / 2);
  if (mirror) ctx.scale(-1, 1);
  if (flip180) ctx.rotate(Math.PI);
  ctx.drawImage(source, -w / 2, -h / 2, w, h);
  return canvas;
}

function canvasToPngBlob(canvas) {
  return new Promise((resolve, reject) => {
    if (typeof canvas.toBlob !== "function") {
      reject(new Error("当前环境不支持 PNG 导出"));
      return;
    }
    canvas.toBlob((blob) => {
      if (blob && blob.size > 0) {
        resolve(blob);
      } else {
        reject(new Error("生成 PNG 图片失败"));
      }
    }, "image/png");
  });
}

function assertVideoReady(videoEl) {
  if (!videoEl || Number(videoEl.readyState) < 2) {
    throw new Error("本机摄像头画面尚未就绪，请稍后再试");
  }
  const width = Math.round(Number(videoEl.videoWidth) || 0);
  const height = Math.round(Number(videoEl.videoHeight) || 0);
  if (width <= 0 || height <= 0) {
    throw new Error("本机摄像头尚未产出有效视频帧");
  }
  return { width, height };
}

/**
 * 从 `<video>` 当前播放帧按用户镜像/旋转方向导出真实 PNG Blob（供桌面 `save_export_file` 白名单保存）。
 */
export async function exportVideoFramePng(videoEl, viewPrefs = {}) {
  const { width, height } = assertVideoReady(videoEl);
  const canvas = drawOrientedToCanvas(videoEl, width, height, viewPrefs);
  const blob = await canvasToPngBlob(canvas);
  return { blob, width, height };
}

/**
 * 从 `<video>` 当前播放帧截取未变换的 PNG data URL，交给创作画板按 `mirror`/`flip180` 摆正（避免双重翻转）。
 */
export function captureVideoReferenceDataUrl(videoEl) {
  const { width, height } = assertVideoReady(videoEl);
  const canvas = drawOrientedToCanvas(videoEl, width, height, { mirror: false, flip180: false });
  const dataUrl = canvas.toDataURL("image/png");
  if (!dataUrl || !dataUrl.startsWith("data:image/png")) {
    throw new Error("截取摄像头参考图失败");
  }
  return { dataUrl, width, height };
}

/**
 * 将小智摄像头 `frame.data_url` 统一导出为真实 PNG Blob（满足桌面端 `export.rs` 仅放行 PNG 的安全白名单）。
 * 无方向变换且原始字节本身已是合法 PNG 时直接复用，避免无谓重编码。
 */
export async function exportImageFramePng(frame, viewPrefs = {}) {
  if (!frame?.data_url) return null;
  const hasTransform = Boolean(viewPrefs?.mirror || viewPrefs?.flip180);
  if (!hasTransform) {
    const rawBlob = dataUrlToBlob(frame.data_url);
    const head = new Uint8Array(await rawBlob.slice(0, 8).arrayBuffer());
    if (isPngBytes(head)) {
      return rawBlob.type === "image/png" ? rawBlob : new Blob([rawBlob], { type: "image/png" });
    }
  }
  const img = await new Promise((resolve, reject) => {
    const el = new Image();
    el.onload = () => resolve(el);
    el.onerror = () => reject(new Error("解码摄像头照片失败"));
    el.src = frame.data_url;
  });
  const width = img.naturalWidth || frame.width || 0;
  const height = img.naturalHeight || frame.height || 0;
  const canvas = drawOrientedToCanvas(img, width, height, viewPrefs);
  return canvasToPngBlob(canvas);
}

async function decodeBlobDrawable(blob) {
  if (!blob || !(blob.size > 0)) {
    throw new Error("当前没有可导出的视频画面");
  }
  if (typeof createImageBitmap === "function") {
    const bitmap = await createImageBitmap(blob);
    return {
      source: bitmap,
      width: bitmap.width,
      height: bitmap.height,
      cleanup: () => bitmap.close?.(),
    };
  }
  const url = URL.createObjectURL(blob);
  try {
    const img = await new Promise((resolve, reject) => {
      const el = new Image();
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error("解码局域网视频帧失败"));
      el.src = url;
    });
    return {
      source: img,
      width: img.naturalWidth,
      height: img.naturalHeight,
      cleanup: () => URL.revokeObjectURL(url),
    };
  } catch (err) {
    URL.revokeObjectURL(url);
    throw err;
  }
}

/**
 * 将局域网 MJPEG 最新 JPEG Blob 按用户镜像/旋转方向重编码为真实 PNG Blob（满足桌面导出白名单）。
 */
export async function exportBlobFramePng(blob, viewPrefs = {}) {
  const decoded = await decodeBlobDrawable(blob);
  try {
    const canvas = drawOrientedToCanvas(decoded.source, decoded.width, decoded.height, viewPrefs);
    const pngBlob = await canvasToPngBlob(canvas);
    return { blob: pngBlob, width: decoded.width, height: decoded.height };
  } finally {
    decoded.cleanup();
  }
}

/**
 * 将局域网 MJPEG 最新 JPEG Blob 转为未变换的 PNG data URL，交给创作画板按 `mirror`/`flip180` 统一摆正。
 */
export async function captureBlobReferenceDataUrl(blob) {
  const decoded = await decodeBlobDrawable(blob);
  try {
    const canvas = drawOrientedToCanvas(decoded.source, decoded.width, decoded.height, {
      mirror: false,
      flip180: false,
    });
    const dataUrl = canvas.toDataURL("image/png");
    if (!dataUrl || !dataUrl.startsWith("data:image/png")) {
      throw new Error("截取局域网摄像头参考图失败");
    }
    return { dataUrl, width: decoded.width, height: decoded.height };
  } finally {
    decoded.cleanup();
  }
}
