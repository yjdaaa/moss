// 创作画板选中元素的本地微调（设计文档 docs/integration/draw-ai-design.md §2.3，DA-05）。
// 纯函数：选中判断、毫米与画布单位换算、切割外框路径落画布、位图换图后的几何、撤回快照与作废规则。
// 画布约定沿用导入 SVG：1 mm 放成 SVG_CANVAS_PX_PER_MM 个画布单位（成品尺寸仍由「宽 / 高」决定）。

import { isDrawReferenceElement } from "./drawReference.js";
import {
  assignElementsToDrawLayer,
  computeDrawElementsBounds,
  DRAW_LAYER_KINDS,
  resolveLayerAssignmentButtons,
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
    ai_edit: kind === "bitmap" ? "" : "矢量仅支持确定性操作，如调整尺寸、换层或加外框。云端语义重绘只能用在图片（位图）上",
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

/** 只识别完整的尺寸和图层短句，避免把复合指令截成第一步。 */
const LOCAL_SIZE = /^(?:缩到|放大到|缩小到|调到|改为|调整到|设为)?(\d+(?:\.\d+)?)(?:mm|毫米)(宽|高)$/i;
const LOCAL_LAYER = /^(?:挪到|放到|移到|移入|放入|转到)(图片雕刻|矢量雕刻|切割)层$/;
const LAYERS = { 图片雕刻: "image", 矢量雕刻: "engrave", 切割: "cut" };
const NOT_LOCAL_PATTERN = /不要|不用|别|勿|取消|去掉外框|去掉边框|删|改成|换成|变成|再|然后|并|同时|和|，|,|。|；|;|层|mm|毫米/i;
const INSTRUCTION_RULES = [
  { action: "cut_frame", pattern: /外框|切割框|加框|边框|挂孔|切下来/ },
  { action: "denoise", pattern: /杂点|噪点|去噪|脏点|干净/ },
  { action: "thin", pattern: /变细|细一点|细一些|细些|太粗|减细/ },
  { action: "thicken", pattern: /加粗|粗一点|粗一些|粗些|变粗|太细/ },
];

/** 一句话 → 本地动作。未命中时先尝试文本解析，再由位图走语义改图。 */
export function parseDrawAiInstruction(text) {
  const instruction = String(text || "").trim();
  if (!instruction) return null;
  const compact = instruction.replace(/\s+/g, "");
  const size = compact.match(LOCAL_SIZE);
  if (size) {
    const field = size[2] === "宽" ? "width_mm" : "height_mm";
    return { action: "scale_to_mm", [field]: Number(size[1]), instruction };
  }
  const layer = compact.match(LOCAL_LAYER);
  if (layer) return { action: "move_to_layer", layer: LAYERS[layer[1]], instruction };
  if (compact.length <= 12 && !NOT_LOCAL_PATTERN.test(compact)) {
    const hits = INSTRUCTION_RULES.filter((r) => r.pattern.test(compact));
    if (hits.length === 1) {
      const action = hits[0].action;
      if (action === "cut_frame" && /挂孔|挂起来/.test(compact)) return { action, hang_hole: true, instruction };
      return { action, instruction };
    }
  }
  return { action: "ai_edit", instruction };
}

/** 围绕原中心缩放。折线以首点为原点，必须连同相对坐标一起缩放。 */
export function scaledElementGeometry(el, { width_mm: w, height_mm: h }) {
  const valid = (mm) => Number.isFinite(mm) && mm >= 1 && mm <= 2000;
  if ((w == null && h == null) || (w != null && !valid(w)) || (h != null && !valid(h))) {
    throw new Error("请指定 1～2000 mm 的宽或高");
  }
  const sx = w == null ? null : w * DRAW_AI_CANVAS_PX_PER_MM / Math.abs(el.width);
  const sy = h == null ? null : h * DRAW_AI_CANVAS_PX_PER_MM / Math.abs(el.height);
  const scaleX = sx ?? sy;
  const scaleY = sy ?? sx;
  const width = el.width * scaleX;
  const height = el.height * scaleY;
  if (!Number.isFinite(width) || !Number.isFinite(height) || Math.max(Math.abs(width), Math.abs(height)) > 2000 * DRAW_AI_CANVAS_PX_PER_MM) {
    throw new Error("这个图形无法按指定尺寸缩放，请检查原始宽高和比例");
  }
  const out = { x: el.x + (el.width - width) / 2, y: el.y + (el.height - height) / 2, width, height };
  if (el.points?.length) {
    const bounds = computeDrawElementsBounds([{ ...el, angle: 0 }]);
    out.x = el.x + (bounds.x - el.x + el.width / 2) * (1 - scaleX);
    out.y = el.y + (bounds.y - el.y + el.height / 2) * (1 - scaleY);
    out.points = el.points.map(([x, y]) => [x * scaleX, y * scaleY]);
  }
  if (el.type === "text") {
    if (Math.abs(scaleX - scaleY) > 1e-6) throw new Error("文字只能等比缩放，请只指定宽或高");
    out.fontSize = el.fontSize * scaleY;
  }
  return out;
}

/** 模型只提供建议动作。操作对象和材料限制始终以当前画布为准。 */
export function validateDrawAiActions(actions, element, surfaceOnlyMaterial) {
  if (!Array.isArray(actions) || actions.length < 1 || actions.length > 3) throw new Error("一次只能执行 1～3 步修改");
  if (drawAiElementKind(element) === "other") throw new Error("这个元素不能微调");
  for (const step of actions) {
    switch (step.action) {
      case "move_to_layer": {
        if (!DRAW_LAYER_KINDS.includes(step.layer)) throw new Error("无法识别目标图层");
        const buttons = resolveLayerAssignmentButtons([element], [element.id], null, { surfaceOnlyMaterial });
        if (buttons[step.layer].disabled) throw new Error(buttons[step.layer].reason);
        break;
      }
      case "cut_frame":
        if (surfaceOnlyMaterial) throw new Error(SURFACE_CUT_DISABLED_REASON);
        if (step.offset_mm != null && (!Number.isFinite(step.offset_mm) || step.offset_mm < 0.5 || step.offset_mm > 20)) {
          throw new Error("切割外框的外扩距离应为 0.5～20 mm");
        }
        if (step.hang_hole != null && typeof step.hang_hole !== "boolean") throw new Error("挂孔选项无效");
        break;
      case "scale_to_mm":
      case "thicken":
      case "thin":
      case "denoise":
        break;
      default:
        throw new Error("无法识别微调动作");
    }
  }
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

/**
 * 判断当前模型设置下是否应先将一句话微调发送给 `draw_text` 文本模型解析：
 * - `draw_text` 为 `disabled` 或 `invalid` 时立即抛错中止（防静默穿透到付费重绘）；
 * - `draw_text` 为 `unconfigured` 时返回 `false`。
 */
export function shouldParseWithDrawTextModel(status) {
  const settings = status?.settings;
  if (!settings?.enabled) return false;
  const textCh = status?.draw_text;
  if (textCh && typeof textCh === "object" && typeof textCh.readiness === "string") {
    if (textCh.readiness === "disabled" || textCh.readiness === "invalid") {
      throw new Error(textCh.reason || "画板文本解析模型已停用或配置失效，已中止请求，不会自动改走付费重绘");
    }
    return textCh.readiness === "ready";
  }
  return Boolean(settings.enabled && status?.has_key && settings.svg_model?.trim());
}

/**
 * 校验未命中本地动作（或文本模型返回 `semantic_edit`）后的选中图形与改图通道就绪度：
 * - 先校验 `settings.enabled` 总开关；
 * - 若选中元素不支持位图云端重绘（如矢量图形）且本次未走 `draw_text` 解析（`!shouldParse`），
 *   精准提示未配置「画板文本与微调」模型，避免张冠李戴报「AI 改图只能用在图片（位图）上」。
 */
export function validatePostParseSelectionAndReadiness(selection, status, shouldParse) {
  const settings = status?.settings;
  if (!settings) throw new Error("读不到 AI 模型设置");
  if (!settings.enabled) {
    throw new Error("AI 生图还没开启，请在顶栏「AI 生图」弹窗的「模型设置」里配置");
  }
  if (selection?.actions?.ai_edit) {
    if (!shouldParse) {
      throw new Error("未配置「画板文本与微调」模型，暂无法解析复杂指令（请先在模型设置里配置文本模型）");
    }
    throw new Error(selection.actions.ai_edit);
  }
  const legacyEnabled = Boolean(settings.enabled && status?.has_key);
  const editCh = status?.draw_edit;
  if (editCh && typeof editCh === "object" && typeof editCh.readiness === "string") {
    if (editCh.readiness === "disabled" || editCh.readiness === "invalid") {
      throw new Error(editCh.reason || "改图模型已停用或配置失效，请在顶栏「AI 生图」弹窗检查");
    }
    if (editCh.readiness !== "ready") {
      const missing = editCh.reason || (!status.has_key && editCh.binding_mode !== "registry_ref" ? "还没填 AI 生图密钥" : "还没选改图模型");
      throw new Error(`${missing}，请在顶栏「AI 生图」弹窗的「模型设置」里配置`);
    }
  } else if (!legacyEnabled || !(settings.edit_model?.trim() || settings.image_model?.trim())) {
    const missing = !status.has_key ? "还没填 AI 生图密钥" : "还没选改图模型";
    throw new Error(`${missing}，请在顶栏「AI 生图」弹窗的「模型设置」里配置`);
  }
}
