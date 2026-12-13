// 创作画板底部选中浮条的动作（DA-05）：加粗线条、去杂点、加切割外框，以及「撤回本次修改」。
// 矢量直接改线宽；位图与切割外框调 POST /api/draw/local-op（laser-core 纯算法，不联网、不需要开启 AI）。
// 撤回（§1.6）：改动用 captureUpdate IMMEDIATELY 进 Excalidraw 原生撤销栈（Cmd/Ctrl+Z 可找回元素），
// 同时自存一份“改动前元素 + 图层”快照给浮条的撤回按钮用；之后画布又变了就作废。
import { useCallback, useMemo, useRef, useState } from "react";
import {
  CaptureUpdateAction,
  convertToExcalidrawElements,
  exportToBlob,
  getCommonBounds,
  newElementWith,
} from "@excalidraw/excalidraw";
import { postJson } from "../../api/client.js";
import { showConfirm } from "../../appDialog.js";
import { computeSceneRevision, selectedElementIds } from "../../drawConnection.js";
import { assignElementsToDrawLayer, resolveDrawLayersMembership } from "../../drawLayers.js";
import {
  AI_EDIT_CONSENT_KEY,
  aiEditUndoValid,
  bitmapThickenRadiusPx,
  createAiEditUndo,
  cutFrameSkeletons,
  DEFAULT_CUT_FRAME_OFFSET_MM,
  elementSizeMm,
  fitInsideBox,
  parseDrawAiInstruction,
  resizedBitmapGeometry,
  resolveDrawAiSelection,
  restoreFromAiEditUndo,
  thickerStrokeWidth,
  thinnerStrokeWidth,
} from "../../drawAiEdit.js";

const ACTION_LABELS = {
  thicken: "加粗线条",
  thin: "变细线条",
  denoise: "去杂点",
  cut_frame: "加切割外框",
  ai_edit: "AI 改图",
};
/** 本地规则能直接做的动作（一句话没命中这些才走 AI 改图）。 */
const LOCAL_ACTION_HINT = "加粗、变细、去杂点、加切割外框";

function readConsent() {
  try {
    return globalThis.localStorage?.getItem(AI_EDIT_CONSENT_KEY) === "1";
  } catch {
    return false;
  }
}

function writeConsent() {
  try {
    globalThis.localStorage?.setItem(AI_EDIT_CONSENT_KEY, "1");
  } catch {
    // 存不下就下次再问
  }
}
/** 矢量元素导出成位图求外框时的放大倍数（画布 4 单位 / mm × 3 ≈ 12 px/mm）。 */
const VECTOR_EXPORT_SCALE = 3;

function loadImageSize(dataURL) {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => resolve({ width: img.naturalWidth, height: img.naturalHeight });
    img.onerror = () => resolve({ width: 0, height: 0 });
    img.src = dataURL;
  });
}

function blobToDataUrl(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ""));
    reader.onerror = () => reject(reader.error || new Error("读取图片失败"));
    reader.readAsDataURL(blob);
  });
}

function newFileId() {
  return `moss-ai-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

async function callLocalOp(body, route = "/api/draw/local-op", timeoutMs = 60_000) {
  const res = await postJson(route, body, { timeoutMs });
  const data = res.data || {};
  if (!res.ok || !data.success) {
    throw new Error((typeof data.result === "string" && data.result) || `HTTP ${res.status}`);
  }
  return data.result;
}

export function useDrawSelectionAiEdit({
  excalidrawAPI,
  canvasElements,
  selectionKey,
  sceneRev,
  layersStateRef,
  persistLayersWithScene,
  sceneDirtyRef,
  setCanvasElements,
  setSceneRev,
  setStatus,
  surfaceOnlyMaterial,
}) {
  const [working, setWorking] = useState("");
  const [undo, setUndo] = useState(null);
  const undoRef = useRef(null);
  undoRef.current = undo;

  const selection = useMemo(() => {
    const appState = excalidrawAPI?.getAppState?.();
    const elements = excalidrawAPI?.getSceneElements?.() || canvasElements;
    return resolveDrawAiSelection(elements, selectedElementIds(appState));
    // selectionKey / canvasElements 变化时重算（appState 不是 React 状态）
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [excalidrawAPI, canvasElements, selectionKey]);

  const canUndo = aiEditUndoValid(undo, sceneRev);

  /** 把新元素列表写回画布（进原生撤销栈），并记下撤回快照。 */
  const commit = useCallback(
    (nextElements, { before, addedIds = [], layersBefore, label }) => {
      const api = excalidrawAPI;
      sceneDirtyRef.current = true;
      api.updateScene({ elements: nextElements, captureUpdate: CaptureUpdateAction.IMMEDIATELY });
      const live = nextElements.filter((el) => !el.isDeleted);
      const rev = computeSceneRevision(live);
      setCanvasElements(nextElements);
      setSceneRev(rev);
      setUndo(createAiEditUndo({ before, addedIds, layers: layersBefore, sceneRevAfter: rev, label }));
    },
    [excalidrawAPI, sceneDirtyRef, setCanvasElements, setSceneRev],
  );

  const runStrokeVector = useCallback(
    (element, action) => {
      const current = excalidrawAPI.getSceneElements();
      const width = action === "thin" ? thinnerStrokeWidth : thickerStrokeWidth;
      const next = current.map((el) =>
        el.id === element.id ? newElementWith(el, { strokeWidth: width(el.strokeWidth) }) : el,
      );
      commit(next, { before: [element], layersBefore: layersStateRef.current, label: ACTION_LABELS[action] });
      return action === "thin" ? "线条已变细" : "线条已加粗";
    },
    [excalidrawAPI, commit, layersStateRef],
  );

  const runBitmapOp = useCallback(
    async (element, action) => {
      const files = excalidrawAPI.getFiles?.() || {};
      const file = files[element.fileId];
      if (!file?.dataURL) throw new Error("找不到这张图片的数据，请重新导入后再试");
      const oldPx = await loadImageSize(file.dataURL);
      const size = elementSizeMm(element);
      const body = { image_data_url: file.dataURL, size, action };
      if (action === "thicken" || action === "thin") body.radius_px = bitmapThickenRadiusPx(oldPx.width, size.width_mm);
      const result = await callLocalOp(body);
      const bitmap = result.bitmap;
      if (!bitmap?.image_data_url) throw new Error("后端没有返回处理后的图片");
      const fileId = newFileId();
      excalidrawAPI.addFiles([{ id: fileId, dataURL: bitmap.image_data_url, mimeType: "image/png", created: Date.now() }]);
      const geometry = resizedBitmapGeometry(element, oldPx, { width: bitmap.width_px, height: bitmap.height_px });
      const current = excalidrawAPI.getSceneElements();
      const next = current.map((el) =>
        el.id === element.id ? newElementWith(el, { fileId, status: "saved", ...geometry }) : el,
      );
      commit(next, { before: [element], layersBefore: layersStateRef.current, label: ACTION_LABELS[action] });
      const stats = result.stats || {};
      const done = { thicken: "线条已加粗", thin: "线条已变细" };
      const parts = [done[action] || `已去掉 ${stats.removed_island_count || 0} 处杂点`];
      return [...parts, ...(result.warnings || [])].join("；");
    },
    [excalidrawAPI, commit, layersStateRef],
  );

  const runCutFrame = useCallback(
    async (element, kind) => {
      let region;
      let imageDataUrl;
      if (kind === "bitmap") {
        const file = (excalidrawAPI.getFiles?.() || {})[element.fileId];
        if (!file?.dataURL) throw new Error("找不到这张图片的数据，请重新导入后再试");
        imageDataUrl = file.dataURL;
        region = { x: element.x, y: element.y, width: element.width, height: element.height, angle: element.angle || 0 };
      } else {
        // 矢量（含导入 SVG）先按画布外观导出成白底位图；导出范围就是元素包围盒（已含旋转）
        const [minX, minY, maxX, maxY] = getCommonBounds([element]);
        const blob = await exportToBlob({
          elements: [element],
          files: excalidrawAPI.getFiles?.() || {},
          appState: { exportBackground: true, viewBackgroundColor: "#ffffff", exportWithDarkMode: false, exportScale: VECTOR_EXPORT_SCALE },
          exportPadding: 0,
          mimeType: "image/png",
        });
        imageDataUrl = await blobToDataUrl(blob);
        region = { x: minX, y: minY, width: Math.max(maxX - minX, 1), height: Math.max(maxY - minY, 1), angle: 0 };
      }
      const result = await callLocalOp({
        image_data_url: imageDataUrl,
        size: elementSizeMm(region),
        action: "add_cut_frame",
        offset_mm: DEFAULT_CUT_FRAME_OFFSET_MM,
      });
      const skeletons = cutFrameSkeletons(result.cut_frame, region);
      if (skeletons.length === 0) throw new Error("没有算出外框");
      const added = convertToExcalidrawElements(skeletons);
      const current = excalidrawAPI.getSceneElements();
      const next = [...current, ...added];
      const layersBefore = layersStateRef.current;
      // 外框放进切割层；画布原来没分层时，把原图形也放进对应雕刻层，否则它会变成“未归层、不雕刻”
      let layers = layersBefore;
      const notes = [];
      if (!resolveDrawLayersMembership(layersBefore, current).hasAssignedLayers) {
        const sourceKind = kind === "bitmap" ? "image" : "engrave";
        const placed = assignElementsToDrawLayer(layers, next, [element.id], sourceKind);
        if (!placed.error) {
          layers = placed.state;
          notes.push(`原图形放入「${sourceKind === "image" ? "图片雕刻" : "矢量雕刻"}」图层`);
        }
      }
      const cut = assignElementsToDrawLayer(layers, next, added.map((el) => el.id), "cut", { surfaceOnlyMaterial });
      if (cut.error) notes.push(`外框没放进切割层：${cut.error}`);
      else {
        layers = cut.state;
        notes.push("外框放入「切割」图层");
      }
      commit(next, { before: [], addedIds: added.map((el) => el.id), layersBefore, label: "加切割外框" });
      if (layers !== layersBefore) persistLayersWithScene(layers);
      return [`已加切割外框（外扩 ${DEFAULT_CUT_FRAME_OFFSET_MM} mm）`, ...notes, ...(result.warnings || [])].join("；");
    },
    [excalidrawAPI, commit, layersStateRef, persistLayersWithScene, surfaceOnlyMaterial],
  );

  /** B 路：把选中位图和一句话发给模型改图，结果按原包围盒原位替换（§2.3）。第一次外发前确认（§2.5）。 */
  const runAiEdit = useCallback(
    async (element, instruction) => {
      if (!readConsent()) {
        const ok = await showConfirm(
          `会把选中的图片和“${instruction}”发给 OpenRouter 上你选的模型修改，按模型计费。以后不再询问。继续吗？`,
          { title: "把图片发给 AI 修改", tone: "warning", confirmText: "发送并修改", cancelText: "取消" },
        );
        if (!ok) return "";
        writeConsent();
      }
      const file = (excalidrawAPI.getFiles?.() || {})[element.fileId];
      if (!file?.dataURL) throw new Error("找不到这张图片的数据，请重新导入后再试");
      const preset = element.customData?.moss_ai?.preset;
      const body = { image_data_url: file.dataURL, instruction, size: elementSizeMm(element) };
      if (["line_art", "woodcut", "photo_engrave"].includes(preset)) body.preset = preset;
      const result = await callLocalOp(body, "/api/draw/ai-edit", 120_000);
      const output = result.output || {};
      if (output.kind !== "bitmap" || !output.image_data_url) throw new Error("模型没有返回图片");
      const fileId = newFileId();
      excalidrawAPI.addFiles([{ id: fileId, dataURL: output.image_data_url, mimeType: "image/png", created: Date.now() }]);
      const geometry = fitInsideBox(element, output.width_px, output.height_px);
      const current = excalidrawAPI.getSceneElements();
      const next = current.map((el) =>
        el.id === element.id
          ? newElementWith(el, {
            fileId,
            status: "saved",
            ...geometry,
            customData: { ...(el.customData || {}), moss_ai: { preset: result.preset } },
          })
          : el,
      );
      commit(next, { before: [element], layersBefore: layersStateRef.current, label: "AI 改图" });
      return ["已按“" + instruction + "”改好并原位替换", ...(result.warnings || [])].join("；");
    },
    [excalidrawAPI, commit, layersStateRef],
  );

  const runAction = useCallback(
    async (action, instruction = "") => {
      if (!excalidrawAPI || working || selection.mode !== "single") return;
      const reason = selection.actions[action];
      if (reason) {
        setStatus(action === "ai_edit" ? `${reason}；能直接做的有：${LOCAL_ACTION_HINT}` : reason);
        return;
      }
      const { element, kind } = selection;
      setWorking(action);
      setStatus(`${ACTION_LABELS[action]}中...`);
      try {
        let message;
        if (action === "cut_frame") message = await runCutFrame(element, kind);
        else if (action === "ai_edit") message = await runAiEdit(element, instruction);
        else if (kind === "vector") message = runStrokeVector(element, action);
        else message = await runBitmapOp(element, action);
        if (message) setStatus(`${message}。不满意可点「撤回本次修改」或按 Ctrl/⌘+Z`);
        else setStatus("已取消，没有发送图片");
      } catch (error) {
        const hint = action === "ai_edit" ? "（在顶栏「AI 生图」弹窗的「模型设置」里配置）" : "";
        setStatus(`${ACTION_LABELS[action]}失败：${error?.message || error}${hint}`);
      } finally {
        setWorking("");
      }
    },
    [excalidrawAPI, working, selection, setStatus, runCutFrame, runAiEdit, runStrokeVector, runBitmapOp],
  );

  /** 浮条一句话输入：本地规则命中就直接做，否则走 AI 改图。 */
  const runInstruction = useCallback(
    async (text) => {
      const parsed = parseDrawAiInstruction(text);
      if (!parsed) return;
      await runAction(parsed.action, parsed.instruction);
    },
    [runAction],
  );

  const undoLast = useCallback(() => {
    const snapshot = undoRef.current;
    if (!excalidrawAPI || !aiEditUndoValid(snapshot, sceneRev)) return;
    const restored = restoreFromAiEditUndo(snapshot, excalidrawAPI.getSceneElements());
    sceneDirtyRef.current = true;
    excalidrawAPI.updateScene({ elements: restored, captureUpdate: CaptureUpdateAction.IMMEDIATELY });
    setCanvasElements(restored);
    setSceneRev(computeSceneRevision(restored.filter((el) => !el.isDeleted)));
    if (snapshot.layers !== layersStateRef.current) persistLayersWithScene(snapshot.layers);
    setUndo(null);
    setStatus(`已撤回「${snapshot.label}」`);
  }, [excalidrawAPI, sceneRev, sceneDirtyRef, setCanvasElements, setSceneRev, layersStateRef, persistLayersWithScene, setStatus]);

  return {
    selection,
    working,
    canUndo,
    undoLabel: canUndo ? undo.label : "",
    runAction,
    runInstruction,
    undoLast,
    commitWithUndo: commit,
  };
}
