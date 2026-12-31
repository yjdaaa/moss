import {
  SUPPORTED_DROP_FORMATS_TEXT,
  classifyMakeFile,
} from "../engrave/makeFileRouter.js";
import { getTopmostModalContainer } from "../ui/modalStack.js";

const EXTRA_BLOCKING_SELECTORS =
  '[data-testid="key-manager-drawer-root"], [data-modal-layer="picker"], .excalidraw .Modal';

/** 仅当拖动载荷包含文件时返回 true；拖选中文字或页面元素一律返回 false。 */
export function isFileDragEvent(dataTransfer) {
  if (!dataTransfer) return false;
  const types = dataTransfer.types ? Array.from(dataTransfer.types) : [];
  if (types.includes("Files")) return true;
  if (dataTransfer.files && dataTransfer.files.length > 0) return true;
  if (dataTransfer.items && dataTransfer.items.length > 0) {
    return Array.from(dataTransfer.items).some((item) => item && item.kind === "file");
  }
  return false;
}

/** 判断事件落点是否位于画板 Excalidraw 内部（保留画板自带拖放）。 */
export function isInsideExcalidrawTarget(target) {
  return Boolean(target && typeof target.closest === "function" && target.closest(".excalidraw"));
}

/** 检查 DOM 中是否有弹窗、抽屉、下拉或审批框处于打开态。 */
export function hasBlockingDomOverlay(doc = globalThis.document, win = globalThis.window) {
  if (!doc) return false;
  if (getTopmostModalContainer(doc, win)) return true;
  const nodes = doc.querySelectorAll?.(EXTRA_BLOCKING_SELECTORS);
  if (!nodes) return false;
  for (const el of nodes) {
    const style = win?.getComputedStyle?.(el);
    if (!style) return true;
    if (style.display !== "none" && style.visibility !== "hidden" && Number(style.opacity || "1") > 0) {
      return true;
    }
  }
  return false;
}

/** 按悬停阶段已知的文件类型生成提示文案；浏览器拿不到类型时用通用说法，绝不猜。 */
export function resolveDropPrompt(kind) {
  switch (kind) {
    case "image":
      return {
        title: "松手，刻这张照片",
        subtitle: "会打开「刻张照片」，只载入预览，不会开始刻",
        tone: "accent",
      };
    case "svg":
    case "dxf":
      return {
        title: "松手，放到画板里",
        subtitle: "会打开「画板」，只在本机处理，不会上传",
        tone: "accent",
      };
    case "gcode":
      return {
        title: "松手，打开这个 G 码",
        subtitle: "只打开预览，不会开始刻",
        tone: "accent",
      };
    case "multiple":
      return {
        title: "一次请只放一个文件",
        subtitle: `支持${SUPPORTED_DROP_FORMATS_TEXT}`,
        tone: "warn",
      };
    case "unsupported":
      return {
        title: "这种文件打不开",
        subtitle: `支持${SUPPORTED_DROP_FORMATS_TEXT}`,
        tone: "warn",
      };
    default:
      return {
        title: "松手就打开",
        subtitle: `支持${SUPPORTED_DROP_FORMATS_TEXT}，只打开预览，不会开始刻`,
        tone: "accent",
      };
  }
}

/**
 * 首页松手后的纯分流决策（复用 makeFileRouter.classifyMakeFile，绝不另写后缀判断，绝不自动开刻）。
 */
export function decideDroppedFiles(files) {
  const list = files ? Array.from(files).filter(Boolean) : [];
  if (list.length === 0) return { action: "ignore" };
  if (list.length > 1) {
    return {
      action: "reject",
      reason: "multiple",
      message: "一次请只放一个文件",
    };
  }
  const file = list[0];
  const kind = classifyMakeFile(file);
  if (kind === "image") {
    return { action: "make", kind, tool: "image", mode: "image", file };
  }
  if (kind === "gcode") {
    return { action: "make", kind, tool: "file", mode: "file", file };
  }
  if (kind === "svg" || kind === "dxf") {
    return { action: "vector", kind, file };
  }
  const displayName = file.name ? `“${file.name}”` : "这个文件";
  return {
    action: "reject",
    reason: "unsupported",
    message: `打不开${displayName}。支持${SUPPORTED_DROP_FORMATS_TEXT}`,
  };
}
