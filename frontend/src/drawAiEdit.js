// 创作画板选中元素的本地微调（设计文档 docs/integration/draw-ai-design.md §2.3，DA-05）。
// 纯函数：选中判断、毫米与画布单位换算、切割外框路径落画布、位图换图后的几何、撤回快照与作废规则。
// 画布约定沿用导入 SVG：1 mm 放成 SVG_CANVAS_PX_PER_MM 个画布单位（成品尺寸仍由「宽 / 高」决定）。

import { isDrawReferenceElement } from "./drawReference.js";
import {
  assignElementsToDrawLayer,
  isBitmapDrawElement,
  isLaserCanvasElement,
  resolveDrawLayersMembership,
  serializeDrawLayersState,
  SURFACE_CUT_DISABLED_REASON,
} from "./drawLayers.js";
import { isVectorImageElement, SVG_CANVAS_PX_PER_MM } from "./svgImport.js";

/** 画布单位 / mm。 */
export const DRAW_AI_CANVAS_PX_PER_MM = SVG_CANVAS_PX_PER_MM;
/** 可以直接改线宽的矢量图形类型。 */
const STROKE_TYPES = new Set(["rectangle", "ellipse", "diamond", "line", "arrow", "freedraw"]);
/** 加粗线条时矢量线宽的上限（画布单位）。 */
export const MAX_VECTOR_STROKE_WIDTH = 16;
/** 位图加粗的目标量（mm），按图片分辨率换成像素半径。 */
const BITMAP_THICKEN_MM = 0.2;
/** 外扩切割框默认距离（mm）。 */
export const DEFAULT_CUT_FRAME_OFFSET_MM = 2;
/** 切割外框线条颜色（与图层面板切割层同色系）。 */
export const CUT_FRAME_STROKE_COLOR = "#e03131";
/** 导出成位图求外框时的放大倍数上限（画布 4 单位 / mm × 3 ≈ 12 px/mm）。 */
const VECTOR_EXPORT_MAX_SCALE = 3;
/** 导出图长边上限（后端解码上限 4096 px，留余量）。 */
const VECTOR_EXPORT_MAX_PX = 4000;

/** 导出放大倍数：默认 3 倍，大图缩小到长边不超过 4000 px。 */
export function vectorExportScale(width, height) {
  const long = Math.max(Number(width) || 0, Number(height) || 0, 1);
  return Math.min(VECTOR_EXPORT_MAX_SCALE, VECTOR_EXPORT_MAX_PX / long);
}

/** 裁剪过或翻转过的图片：像素级微调与原图对不上，这类只允许加外框（走导出图）。 */
export function isTransformedBitmap(el) {
  const scale = Array.isArray(el?.scale) ? el.scale : [1, 1];
  return Boolean(el?.crop) || scale.some((v) => Number(v) < 0);
}

/** 图层状态的比较键（撤回快照判断“之后图层改过没有”）。 */
export function drawLayersKey(layersState) {
  return JSON.stringify(serializeDrawLayersState(layersState) ?? null);
}

/**
 * 画布从“不分层”切到“分层”时，把还没归层的可雕刻图形放进各自默认的层（位图 → 图片雕刻，其余 → 矢量雕刻），
 * 免得它们变成“未归层、不会雕刻”。绑定在图形里的文字跟随容器，不单独放。
 */
export function assignUnlayeredToDefaultLayers(layersState, elements) {
  const membership = resolveDrawLayersMembership(layersState, elements);
  const pending = membership.unassignedElements.filter((el) => isLaserCanvasElement(el) && !el.containerId);
  let state = layersState;
  let count = 0;
  for (const kind of ["image", "engrave"]) {
    const ids = pending.filter((el) => (kind === "image") === isBitmapDrawElement(el)).map((el) => el.id);
    if (ids.length === 0) continue;
    const outcome = assignElementsToDrawLayer(state, elements, ids, kind);
    if (!outcome.error) {
      state = outcome.state;
      count += outcome.assignedCount;
    }
  }
  return { state, count };
}

/** 选中的元素属于哪一类，决定浮条亮哪些按钮。 */
export function drawAiElementKind(el) {
  if (!el || el.isDeleted) return "other";
  if (el.type === "image") {
    if (isDrawReferenceElement(el)) return "other";
    return isVectorImageElement(el) ? "vector_image" : "bitmap";
  }
  if (STROKE_TYPES.has(el.type)) return "vector";
  if (el.type === "text") return "text";
  return "other";
}

/**
 * 浮条状态：未选中隐藏，多选只提示，单选按元素类型给出可用按钮与不可用原因。
 * @returns {{ mode: "none" | "multi" | "single", element: object | null, kind: string,
 *   actions: { thicken: string, denoise: string, cut_frame: string } }}
 *   `actions` 的值为空串表示可用，否则是不可用原因。
 */
export function resolveDrawAiSelection(elements, selectedIds, { surfaceOnlyMaterial = false } = {}) {
  const ids = new Set(Array.isArray(selectedIds) ? selectedIds : []);
  const chosen = (Array.isArray(elements) ? elements : []).filter((el) => el && !el.isDeleted && ids.has(el.id));
  const none = { thicken: "", thin: "", denoise: "", cut_frame: "", ai_edit: "" };
  if (chosen.length === 0) return { mode: "none", element: null, kind: "other", actions: none };
  // 带文字的图形：文字元素与容器同属一个选中，按容器算一个
  const roots = chosen.filter((el) => !(el.containerId && ids.has(el.containerId)));
  if (roots.length > 1) return { mode: "multi", element: null, kind: "other", actions: none };
  const element = roots[0];
  const kind = drawAiElementKind(element);
  const actions = {
    thicken: "",
    thin: "",
    denoise: kind === "bitmap" ? "" : "去杂点只用于位图（AI 生成或导入的图片）",
    cut_frame:
      kind === "other"
        ? "这个元素不能加切割外框"
        : surfaceOnlyMaterial
          ? SURFACE_CUT_DISABLED_REASON
          : "",
    ai_edit: kind === "bitmap" ? "" : "AI 改图只能用在图片（位图）上",
  };
  const strokeWidth = Number(element.strokeWidth) || 0;
  if (kind === "bitmap" && isTransformedBitmap(element)) {
    const reason = "裁剪或翻转过的图片不能直接改像素，请先还原；加切割外框可以用";
    actions.thicken = reason;
    actions.thin = reason;
    actions.denoise = reason;
    actions.ai_edit = reason;
  } else if (kind === "vector_image") {
    actions.thicken = "导入的 SVG / DXF 线宽由原文件决定，不能在这里加粗";
    actions.thin = "导入的 SVG / DXF 线宽由原文件决定，不能在这里变细";
  } else if (kind === "text") {
    actions.thicken = "文字请改字号或换粗体，不能在这里加粗";
    actions.thin = "文字请改字号，不能在这里变细";
  } else if (kind === "other") {
    actions.thicken = "这个元素不能加粗";
    actions.thin = "这个元素不能变细";
  } else if (kind === "vector") {
    if (strokeWidth >= MAX_VECTOR_STROKE_WIDTH) actions.thicken = "线条已经最粗了";
    if (strokeWidth <= 1) actions.thin = "线条已经最细了";
  }
  return { mode: "single", element, kind, actions };
}

/** 元素在画布上的物理尺寸（mm）。 */
export function elementSizeMm(el) {
  return {
    width_mm: Math.max(Math.abs(Number(el?.width) || 0), 1) / DRAW_AI_CANVAS_PX_PER_MM,
    height_mm: Math.max(Math.abs(Number(el?.height) || 0), 1) / DRAW_AI_CANVAS_PX_PER_MM,
  };
}

/** 位图加粗的像素半径：约 0.2 mm，按图片每毫米像素数换算，限 1～20。 */
export function bitmapThickenRadiusPx(naturalWidth, widthMm) {
  const pxPerMm = Number(naturalWidth) / Number(widthMm);
  if (!Number.isFinite(pxPerMm) || pxPerMm <= 0) return 1;
  return Math.min(20, Math.max(1, Math.round(pxPerMm * BITMAP_THICKEN_MM)));
}

/** 矢量加粗后的线宽：约 1.5 倍、至少 +1，不超过上限。 */
export function thickerStrokeWidth(strokeWidth) {
  const current = Math.max(Number(strokeWidth) || 1, 0.5);
  return Math.min(MAX_VECTOR_STROKE_WIDTH, Math.max(current + 1, Math.round(current * 1.5)));
}

/** 矢量变细后的线宽：约 2/3、至少 -1，不低于 1。 */
export function thinnerStrokeWidth(strokeWidth) {
  const current = Math.max(Number(strokeWidth) || 1, 1);
  return Math.max(1, Math.min(current - 1, Math.round(current / 1.5)));
}

/** 浮条一句话输入的本地规则（§2.3 A 路优先）：能直接做的不调模型，其余才走 AI 改图。
 * 只认短命令；带否定、“改成 / 换成”、或几件事连在一起的句子不套本地规则，交给 AI 改图（“去掉外框”不会反而加外框）。 */
const LOCAL_RULE_MAX_CHARS = 12;
const NOT_LOCAL_PATTERN = /不要|不用|别|勿|取消|去掉外框|去掉边框|删|改成|换成|变成|再|然后|并且|同时|和|，|,|。|；|;/;
const INSTRUCTION_RULES = [
  { action: "cut_frame", pattern: /外框|切割框|加框|边框|挂孔|切下来/ },
  { action: "denoise", pattern: /杂点|噪点|去噪|脏点|干净/ },
  { action: "thin", pattern: /变细|细一点|细一些|细些|太粗|减细/ },
  { action: "thicken", pattern: /加粗|粗一点|粗一些|粗些|变粗|太细/ },
];

/** 一句话 → 本地动作或 `ai_edit`（空串返回 null）。 */
export function parseDrawAiInstruction(text) {
  const trimmed = String(text || "").trim();
  if (!trimmed) return null;
  const local = trimmed.length <= LOCAL_RULE_MAX_CHARS && !NOT_LOCAL_PATTERN.test(trimmed);
  const rule = local ? INSTRUCTION_RULES.find((r) => r.pattern.test(trimmed)) : null;
  return rule ? { action: rule.action, instruction: trimmed } : { action: "ai_edit", instruction: trimmed };
}

/** 第一次把图片发给模型前的确认已做过（本机记住，§2.5）。 */
export const AI_EDIT_CONSENT_KEY = "moss.draw.aiEditConsent.v1";

/** 新图按宽高比放进原包围盒（居中、不超出），用于 AI 改图原位替换。 */
export function fitInsideBox(box, widthPx, heightPx) {
  if (!(widthPx > 0) || !(heightPx > 0) || !(box.width > 0) || !(box.height > 0)) {
    return { x: box.x, y: box.y, width: box.width, height: box.height };
  }
  const scale = Math.min(box.width / widthPx, box.height / heightPx);
  const width = widthPx * scale;
  const height = heightPx * scale;
  return { x: box.x + (box.width - width) / 2, y: box.y + (box.height - height) / 2, width, height };
}

/**
 * 位图换成后端返回的新图后的几何：加粗补白边时像素变多，按新旧像素比例放大并保持中心不动。
 */
export function resizedBitmapGeometry(el, oldPx, newPx) {
  const known = oldPx?.width > 0 && oldPx?.height > 0 && newPx?.width > 0 && newPx?.height > 0;
  const width = known ? (el.width * newPx.width) / oldPx.width : el.width;
  const height = known ? (el.height * newPx.height) / oldPx.height : el.height;
  return {
    x: el.x + (el.width - width) / 2,
    y: el.y + (el.height - height) / 2,
    width,
    height,
  };
}

/**
 * 后端外框路径（mm，以区域左上角为原点）→ Excalidraw 闭合折线骨架。
 * `region` 是送给后端那张图在画布上的范围（位图为元素本身，可带旋转；矢量为导出时的包围盒，angle 为 0）。
 */
export function cutFrameSkeletons(paths, region) {
  const { x, y, width, height, angle = 0 } = region;
  const sizeMm = elementSizeMm({ width, height });
  const sx = Math.abs(width) / sizeMm.width_mm;
  const sy = Math.abs(height) / sizeMm.height_mm;
  const cx = x + width / 2;
  const cy = y + height / 2;
  const cos = Math.cos(angle);
  const sin = Math.sin(angle);
  const toCanvas = ([mx, my]) => {
    const px = x + mx * sx - cx;
    const py = y + my * sy - cy;
    return [cx + px * cos - py * sin, cy + px * sin + py * cos];
  };
  return (Array.isArray(paths) ? paths : [])
    .filter((path) => Array.isArray(path) && path.length >= 4)
    .map((path) => {
      const points = path.map(toCanvas);
      const [ox, oy] = points[0];
      const relative = points.map(([px, py]) => [px - ox, py - oy]);
      // 后端保证首尾相同；浮点误差下强制闭合，让后端按闭合图形切割
      relative[relative.length - 1] = [0, 0];
      const xs = relative.map((p) => p[0]);
      const ys = relative.map((p) => p[1]);
      return {
        type: "line",
        x: ox,
        y: oy,
        // 线条的宽高按点的范围给出（不给时 Excalidraw 留默认值，别处按 x + width 排位置会算错）
        width: Math.max(...xs) - Math.min(...xs),
        height: Math.max(...ys) - Math.min(...ys),
        points: relative,
        strokeColor: CUT_FRAME_STROKE_COLOR,
        backgroundColor: "transparent",
        strokeWidth: 1,
        roughness: 0,
        customData: { moss_cut_frame: true },
      };
    });
}

/**
 * 撤回快照：改动前的元素（按 id）、新增的元素 id、改动前的图层，以及改动后的画布版本。
 * 之后画布版本一变（用户又改了别的）就作废，避免一键撤回把之后画的东西一起抹掉（§1.6）。
 */
export function createAiEditUndo({ before, addedIds = [], layers, sceneRevAfter, layersKeyAfter = "", label }) {
  return {
    // 存副本：Excalidraw 挪动元素时会原地改对象
    before: new Map((before || []).map((el) => [el.id, { ...el }])),
    addedIds: new Set(addedIds),
    layers,
    sceneRevAfter,
    layersKeyAfter,
    label,
  };
}

/** 撤回快照是否仍然有效：画布版本没变，且（给了图层键时）图层也没再改过。 */
export function aiEditUndoValid(undo, sceneRev, layersKey) {
  if (!undo || !undo.sceneRevAfter || undo.sceneRevAfter !== sceneRev) return false;
  return layersKey === undefined || !undo.layersKeyAfter || undo.layersKeyAfter === layersKey;
}

/** 按快照还原：改过的元素换回原样（版本号往上加，让画布认作新改动），新增的元素标删除。 */
export function restoreFromAiEditUndo(undo, currentElements, nonce = () => Math.floor(Math.random() * 2 ** 31)) {
  const now = Date.now();
  return (Array.isArray(currentElements) ? currentElements : []).map((el) => {
    const bump = { version: (Number(el.version) || 0) + 1, versionNonce: nonce(), updated: now };
    if (undo.addedIds.has(el.id)) return { ...el, ...bump, isDeleted: true };
    const original = undo.before.get(el.id);
    return original ? { ...original, ...bump } : el;
  });
}
