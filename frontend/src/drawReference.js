/**
 * 摄像头画面 → 创作画板参考底图（2026-11-26）。
 *
 * 小智板载摄像头与激光平台之间没有标定，照片只能当“看着摆位置”的参考：
 * 放进画板后默认可选中拖动、半透明、垫在最底层，带 `customData.moss_reference`；
 * 生成刀路时前端导出图片不含它，后端 `sketch.rs` 也跳过它——参考底图永远不会被雕刻。
 */
export const DRAW_REFERENCE_EVENT = "moss:draw-reference";

let pending = null;

/** 摄像头页交出一张参考图（只在内存里传递，不写本机存储）。 */
export function offerDrawReference(reference) {
  pending = reference && typeof reference.dataUrl === "string" ? reference : null;
  if (pending && typeof window !== "undefined") window.dispatchEvent(new CustomEvent(DRAW_REFERENCE_EVENT));
}

/** 画板取走待放入的参考图（取一次即清空）。 */
export function takeDrawReference() {
  const out = pending;
  pending = null;
  return out;
}

/** 是否为参考底图元素（不参与雕刻）。 */
export function isDrawReferenceElement(element) {
  return Boolean(element && element.customData?.moss_reference === true);
}

/**
 * 是否为临时摄像头参考底图（本机 USB / 局域网视频源）：
 * 仅用于当前会话摆位参考，绝不写入本机自动存档、后端画板同步或加工预览 `scene_json`。
 */
export function isTemporaryDrawReferenceElement(element) {
  return Boolean(isDrawReferenceElement(element) && element.customData?.temporary === true);
}

/**
 * 从元素列表与文件表中彻底剥离临时摄像头参考底图，并仅保留未删除非临时元素实际引用的文件
 *（同时清掉 Excalidraw `getFiles()` 中已删除/被替换临时底图留下的孤儿文件）。
 */
export function stripTemporaryDrawReferences(elements, files = {}) {
  const list = Array.isArray(elements) ? elements : [];
  const keptElements = [];
  const keptFileIds = new Set();
  for (const el of list) {
    if (isTemporaryDrawReferenceElement(el)) {
      continue;
    }
    keptElements.push(el);
    if (el && !el.isDeleted && el.fileId) {
      keptFileIds.add(el.fileId);
    }
  }
  const sourceFiles = files && typeof files === "object" ? files : {};
  const keptFiles = {};
  for (const [id, file] of Object.entries(sourceFiles)) {
    if (!keptFileIds.has(id)) continue;
    keptFiles[id] = file;
  }
  return { elements: keptElements, files: keptFiles };
}

/** 参考图在画布上的默认显示宽度（画布像素，对应 120 mm × 4 px/mm）。 */
export const DRAW_REFERENCE_WIDTH = 480;
export const DRAW_REFERENCE_PX_PER_MM = 4;

/**
 * 参考底图元素的骨架（交给 `convertToExcalidrawElements`）：按摄像头页的镜像 / 旋转 180° 摆正，
 * 优先按当前机器有效幅面宽度（`widthMm * 4`）缩放、缺省回退 `DRAW_REFERENCE_WIDTH`，
 * 默认不锁定（可直接选中拖动调整位置，需要固定时右键锁定）、45% 透明度，放在现有内容左上方。
 */
export function drawReferenceSkeleton({
  fileId,
  naturalWidth,
  naturalHeight,
  mirror = false,
  flip180 = false,
  device = "",
  temporary = false,
  widthMm = null,
  at = { x: 0, y: 0 },
}) {
  const ratio = naturalWidth > 0 && naturalHeight > 0 ? naturalHeight / naturalWidth : 0.75;
  const bedWidthMm = Number(widthMm);
  const width = Number.isFinite(bedWidthMm) && bedWidthMm > 0
    ? Math.round(bedWidthMm * DRAW_REFERENCE_PX_PER_MM)
    : DRAW_REFERENCE_WIDTH;
  const height = Math.round(width * ratio);
  return {
    type: "image",
    x: at.x,
    y: at.y,
    width,
    height,
    fileId,
    status: "saved",
    locked: false,
    opacity: 45,
    angle: flip180 ? Math.PI : 0,
    scale: [mirror ? -1 : 1, 1],
    customData: {
      moss_reference: true,
      ...(temporary ? { temporary: true } : {}),
      source: "camera",
      device: String(device || ""),
    },
  };
}
