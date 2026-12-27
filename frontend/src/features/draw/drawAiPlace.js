import { fitDrawContent } from "./fitDrawContent.js";
import { convertToExcalidrawElements } from "@excalidraw/excalidraw";
import { showConfirm } from "../../ui/appDialog.js";
import { assignUnlayeredToDefaultLayers } from "./drawAiEdit.js";
import {
  DRAW_AI_LAYER_LABELS,
  canvasSizeFromMm,
  drawAiBitmapSizeMm,
  drawAiPlacementOrigin,
  drawAiPreset,
  planDrawAiLayerAssignment,
} from "./drawAiGenerate.js";
import { hasSceneImageElements } from "../../shared/engrave/drawConnection.js";
import { assignElementsToDrawLayer, resolveDrawLayersMembership } from "./drawLayers.js";
import { extractSvgVectors } from "../../shared/engrave/svgImport.js";

/**
 * 将 AI 生图结果落到画布：
 * - 按预设与材料决定是否自动分层（通用表面材料不能切割，先经确认改放线条雕刻层）；
 * - 统一经 `selectionAi.commitWithUndo` 一次写回，避免原生撤销与上一步混在一起。
 */
export async function placeAiResultOnCanvas({
  result,
  excalidrawAPI,
  layersStateRef,
  engraveRoute,
  isSurfaceOnlyLibMat,
  buildImportedVectorElement,
  selectionAi,
  setLayersPanelOpen,
  setHasSceneImages,
  setStatus,
  showConfirmFn = showConfirm,
}) {
  const api = excalidrawAPI;
  if (!api) throw new Error("画板还没有加载完成");
  const preset = drawAiPreset(result.preset);
  const before = api.getSceneElements();
  const layersBefore = layersStateRef.current;
  const layered = resolveDrawLayersMembership(layersBefore, before).hasAssignedLayers;
  let plan = planDrawAiLayerAssignment({
    layered,
    layer: result.layer,
    engraveRoute,
    existingElements: before,
    surfaceOnlyMaterial: isSurfaceOnlyLibMat,
  });
  let convertedFromCut = false;
  if (plan.needsCutFallbackConfirm) {
    const ok = await showConfirmFn(
      `${plan.blockedReason}。是否改为放入「${DRAW_AI_LAYER_LABELS[plan.fallbackLayer]}」？（取消则不放到画布，不改动现有图层）`,
      {
        title: "当前材料不支持切割",
        tone: "warning",
        confirmText: `改为${DRAW_AI_LAYER_LABELS[plan.fallbackLayer]}`,
        cancelText: "取消",
      },
    );
    if (!ok) {
      const msg = `未放到画布：${plan.blockedReason}`;
      setStatus(msg);
      return msg;
    }
    convertedFromCut = true;
    plan = planDrawAiLayerAssignment({
      layered,
      layer: plan.fallbackLayer,
      engraveRoute,
      existingElements: before,
      surfaceOnlyMaterial: isSurfaceOnlyLibMat,
    });
  }
  let element;
  let placedSize = result.size;
  if (result.output?.kind === "svg") {
    const parsed = extractSvgVectors(result.output.svg);
    // 只建元素、不写回；下面经撤销入口一次写回，原生撤销才能单独撤掉这一步
    element = buildImportedVectorElement({
      name: `AI ${preset.label}.svg`,
      data: parsed.data,
      sizeMm: { width: result.size.width_mm, height: result.size.height_mm },
      naturalMm: parsed.sizeMm,
      svg: parsed.svg,
      api,
    });
    if (!element) throw new Error("矢量没能放到画布上");
  } else {
    placedSize = drawAiBitmapSizeMm(result);
    const fileId = `moss-ai-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
    api.addFiles([{ id: fileId, dataURL: result.output.image_data_url, mimeType: "image/png", created: Date.now() }]);
    const at = drawAiPlacementOrigin(before);
    [element] = convertToExcalidrawElements([
      {
        type: "image",
        x: at.x,
        y: at.y,
        ...canvasSizeFromMm(placedSize),
        fileId,
        status: "saved",
        customData: { moss_ai: { preset: result.preset } },
      },
    ]);
  }
  const next = [...before, element];
  let layers = layersBefore;
  const notes = [];
  if (convertedFromCut) notes.push("表面通用材料不支持切割，已按确认改为线条雕刻");
  if (plan.assign) {
    let existingAssignedCount = 0;
    if (!layered) {
      const placed = assignUnlayeredToDefaultLayers(layers, before);
      layers = placed.state;
      existingAssignedCount = placed.count;
    }
    const outcome = assignElementsToDrawLayer(layers, next, [element.id], plan.targetLayer, {
      surfaceOnlyMaterial: isSurfaceOnlyLibMat,
    });
    if (outcome.error) {
      throw new Error(outcome.error);
    }
    layers = outcome.state;
    const layerLabel = DRAW_AI_LAYER_LABELS[plan.targetLayer];
    if (!layered) {
      const existingPart = existingAssignedCount > 0 ? `原有 ${existingAssignedCount} 个图形放进了默认的雕刻层，` : "";
      const reasonPart =
        plan.autoLayerReason === "route_mismatch"
          ? "当前路线为转图片，避免矢量被转成位图，"
          : plan.autoLayerReason === "mixed_media"
            ? "画布同时含位图与矢量，"
            : "";
      notes.push(`已自动分层：画布改为分层加工，${reasonPart}${existingPart}本次结果放入「${layerLabel}」图层`);
    } else {
      notes.push(`放入「${layerLabel}」图层`);
    }
  }
  selectionAi.commitWithUndo(next, { before: [], addedIds: [element.id], layersBefore, layersAfter: layers, label: "AI 生图" });
  if (layers !== layersBefore) setLayersPanelOpen(true);
  setHasSceneImages(hasSceneImageElements(next));
  setTimeout(() => fitDrawContent(api, [element]), 40);
  const text = [
    `已放到画布：${preset.label}（${Number(placedSize.width_mm).toFixed(0)}×${Number(placedSize.height_mm).toFixed(0)} mm）`,
    ...notes,
    "不满意可点「撤回本次修改」",
  ].join("；");
  setStatus(text);
  return text;
}
