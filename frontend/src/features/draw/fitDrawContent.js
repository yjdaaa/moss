import { computeDrawElementsBounds } from "./drawLayers.js";

const MIN_FIT_ZOOM = 0.1;
const MAX_FIT_ZOOM = 3;
const FIT_ZOOM_FACTOR = 0.88;

/** 计算把图案与材料板一起放进画面所需的 `scrollX / scrollY / zoom`（纯函数，便于单测）。 */
export function computeFitViewport({
  elementBounds = null,
  boardRect = null,
  viewportWidth = 0,
  viewportHeight = 0,
} = {}) {
  const width = Number(viewportWidth);
  const height = Number(viewportHeight);
  if (!Number.isFinite(width) || width <= 0 || !Number.isFinite(height) || height <= 0) return null;

  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const box of [elementBounds, boardRect]) {
    if (!box || !Number.isFinite(box.x) || !Number.isFinite(box.y)) continue;
    if (!Number.isFinite(box.width) || box.width <= 0 || !Number.isFinite(box.height) || box.height <= 0) continue;
    minX = Math.min(minX, box.x);
    minY = Math.min(minY, box.y);
    maxX = Math.max(maxX, box.x + box.width);
    maxY = Math.max(maxY, box.y + box.height);
  }
  if (!Number.isFinite(minX) || !Number.isFinite(minY) || !Number.isFinite(maxX) || !Number.isFinite(maxY)) {
    return null;
  }

  // 顶部留出工具条、状态条与板子外沿标签高度；矮横屏保持上下对称留白让图案居中、标签顺延放板子侧沿。
  const isShortLandscape = height <= 300;
  const isCompactPortrait = !isShortLandscape && height <= 520 && width <= 760;
  const padX = Math.min(isShortLandscape ? 48 : 36, width * 0.08);
  const padTop = isShortLandscape
    ? Math.min(58, height * 0.26)
    : isCompactPortrait
      ? Math.min(156, height * 0.37)
      : Math.min(144, height * 0.28);
  const padBottom = isShortLandscape
    ? Math.min(58, height * 0.26)
    : isCompactPortrait
      ? Math.min(72, height * 0.17)
      : Math.min(76, height * 0.16);
  const availW = Math.max(width - padX * 2, width * 0.5);
  const availH = Math.max(height - padTop - padBottom, height * 0.42);
  const boxW = Math.max(maxX - minX, 1);
  const boxH = Math.max(maxY - minY, 1);

  const rawZoom = Math.min(availW / boxW, availH / boxH) * FIT_ZOOM_FACTOR;
  const zoom = Math.min(MAX_FIT_ZOOM, Math.max(MIN_FIT_ZOOM, Math.floor(rawZoom * 100) / 100));
  const vpCenterX = padX + availW / 2;
  const vpCenterY = padTop + availH / 2;
  const boxCenterX = (minX + maxX) / 2;
  const boxCenterY = (minY + maxY) / 2;

  return {
    scrollX: vpCenterX / zoom - boxCenterX,
    scrollY: vpCenterY / zoom - boxCenterY,
    zoom,
  };
}

/**
 * 让图案和材料板一起回到画面中间；空画布时把板子放进画面。
 * 不修改任何元素坐标，也不触发 sceneRev 变更。
 */
export function fitDrawContent(api, elements = null, boardRect = null) {
  if (!api) return false;
  const appState = api.getAppState?.();
  if (!appState) return false;
  const live = Array.isArray(elements)
    ? elements.filter((el) => el && !el.isDeleted)
    : (api.getSceneElements?.() || []).filter((el) => el && !el.isDeleted);
  const elementBounds = computeDrawElementsBounds(live);
  const next = computeFitViewport({
    elementBounds,
    boardRect,
    viewportWidth: appState.width,
    viewportHeight: appState.height,
  });
  if (!next) return false;
  api.updateScene({
    appState: {
      scrollX: next.scrollX,
      scrollY: next.scrollY,
      zoom: { value: next.zoom },
    },
  });
  return true;
}
