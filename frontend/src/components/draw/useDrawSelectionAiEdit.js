// 创作画板底部选中浮条的动作（DA-05 / DA-12）：加粗 / 变细线条、去杂点、加切割外框、一句话 AI 改图，以及「撤回本次修改」。
// 矢量直接改线宽；位图与切割外框调 POST /api/draw/local-op（laser-core 纯算法，不联网、不需要开启 AI）；
// AI 改图调 POST /api/draw/ai-edit（第一次外发图片前确认）。
// 撤回（§1.6）：所有改动只经 commit() 用 captureUpdate IMMEDIATELY 写进 Excalidraw 原生撤销栈（Cmd/Ctrl+Z 可找回元素），
// 同时自存一份“改动前元素 + 图层”快照给浮条的撤回按钮用；之后画布或图层又变了就作废。
// 异步请求回来后按 id 重新取元素：已删除或换了图就放弃结果，只是挪了位置就跟着新位置走。
import { useCallback, useMemo, useRef, useState } from "react";
import {
  CaptureUpdateAction,
  convertToExcalidrawElements,
  exportToBlob,
  getCommonBounds,
  newElementWith,
} from "@excalidraw/excalidraw";
import { getJson, postJson } from "../../api/client.js";
import { showConfirm } from "../../appDialog.js";
import { computeSceneRevision, selectedElementIds } from "../../drawConnection.js";
import {
  assignElementsToDrawLayer,
  resolveDrawLayersMembership,
  SURFACE_CUT_DISABLED_REASON,
} from "../../drawLayers.js";
import {
  AI_EDIT_CONSENT_KEY,
  aiEditUndoValid,
  assignUnlayeredToDefaultLayers,
  bitmapThickenRadiusPx,
  createAiEditUndo,
  cutFrameSkeletons,
  DEFAULT_CUT_FRAME_OFFSET_MM,
  drawLayersKey,
  elementSizeMm,
  fitInsideBox,
  isTransformedBitmap,
  parseDrawAiInstruction,
  resizedBitmapGeometry,
  resolveDrawAiSelection,
  restoreFromAiEditUndo,
  thickerStrokeWidth,
  thinnerStrokeWidth,
  vectorExportScale,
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
const GONE_MESSAGE = "处理期间这个图形被删除或换了图，已放弃这次结果";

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

/** AI 改图前确认模型已配好（不然先别问用户要不要外发）。返回不能用的原因，空串表示可以。 */
async function aiEditBlockedReason() {
  const res = await getJson("/api/draw/ai-settings");
  const status = res.ok && res.data?.success ? res.data.result : null;
  if (!status) return "读不到 AI 模型设置";
  const settings = status.settings || {};
  if (!settings.enabled) return "AI 生图还没开启";
  if (!status.has_key) return "还没填 OpenRouter 密钥";
  if (!String(settings.edit_model || settings.image_model || "").trim()) return "还没选生图（改图）模型";
  return "";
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
  const surfaceOnlyRef = useRef(Boolean(surfaceOnlyMaterial));
  surfaceOnlyRef.current = Boolean(surfaceOnlyMaterial);

  const selection = useMemo(() => {
    const appState = excalidrawAPI?.getAppState?.();
    const elements = excalidrawAPI?.getSceneElements?.() || canvasElements;
    return resolveDrawAiSelection(elements, selectedElementIds(appState), { surfaceOnlyMaterial });
    // selectionKey / canvasElements 变化时重算（appState 不是 React 状态）
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [excalidrawAPI, canvasElements, selectionKey, surfaceOnlyMaterial]);

  const canUndo = aiEditUndoValid(undo, sceneRev, drawLayersKey(layersStateRef.current));

  /** 按 id 取画布上的当前元素；已删除返回 null。 */
  const liveElement = useCallback(
    (id) => excalidrawAPI.getSceneElements().find((el) => el.id === id && !el.isDeleted) || null,
    [excalidrawAPI],
  );

  /**
   * 唯一的写回入口：新元素列表经 IMMEDIATELY 进原生撤销栈，图层有变化时一并保存，并记下撤回快照。
   * 新增元素也必须走这里（不能先用别的 updateScene 加进去），否则原生撤销会把它和上一步混在一起。
   */
  const commit = useCallback(
    (nextElements, { before, addedIds = [], layersBefore, layersAfter = layersBefore, label }) => {
      const api = excalidrawAPI;
      sceneDirtyRef.current = true;
      api.updateScene({ elements: nextElements, captureUpdate: CaptureUpdateAction.IMMEDIATELY });
      if (layersAfter !== layersBefore) persistLayersWithScene(layersAfter);
      const live = nextElements.filter((el) => !el.isDeleted);
      const rev = computeSceneRevision(live);
      setCanvasElements(nextElements);
      setSceneRev(rev);
      setUndo(
        createAiEditUndo({
          before,
          addedIds,
          layers: layersBefore,
          sceneRevAfter: rev,
          layersKeyAfter: drawLayersKey(layersAfter),
          label,
        }),
      );
    },
    [excalidrawAPI, sceneDirtyRef, persistLayersWithScene, setCanvasElements, setSceneRev],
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

  /** 把后端返回的新图换到元素上（按 id 重新取元素，换图前后中心不动或放进原框）。 */
  const swapBitmap = useCallback(
    (elementId, fileIdBefore, dataURL, geometryOf, extra, label) => {
      const current = liveElement(elementId);
      if (!current || current.fileId !== fileIdBefore) throw new Error(GONE_MESSAGE);
      const fileId = newFileId();
      excalidrawAPI.addFiles([{ id: fileId, dataURL, mimeType: "image/png", created: Date.now() }]);
      const updates = { fileId, status: "saved", ...geometryOf(current), ...(extra ? extra(current) : {}) };
      const next = excalidrawAPI.getSceneElements().map((el) => (el.id === elementId ? newElementWith(el, updates) : el));
      commit(next, { before: [current], layersBefore: layersStateRef.current, label });
    },
    [excalidrawAPI, liveElement, commit, layersStateRef],
  );

  const runBitmapOp = useCallback(
    async (element, action) => {
      const file = (excalidrawAPI.getFiles?.() || {})[element.fileId];
      if (!file?.dataURL) throw new Error("找不到这张图片的数据，请重新导入后再试");
      const oldPx = await loadImageSize(file.dataURL);
      const size = elementSizeMm(element);
      const body = { image_data_url: file.dataURL, size, action };
      if (action === "thicken" || action === "thin") body.radius_px = bitmapThickenRadiusPx(oldPx.width, size.width_mm);
      const result = await callLocalOp(body);
      const bitmap = result.bitmap;
      if (!bitmap?.image_data_url) throw new Error("后端没有返回处理后的图片");
      swapBitmap(
        element.id,
        element.fileId,
        bitmap.image_data_url,
        (current) => resizedBitmapGeometry(current, oldPx, { width: bitmap.width_px, height: bitmap.height_px }),
        null,
        ACTION_LABELS[action],
      );
      const stats = result.stats || {};
      const done = { thicken: "线条已加粗", thin: "线条已变细" };
      const parts = [done[action] || `已去掉 ${stats.removed_island_count || 0} 处杂点`];
      return [...parts, ...(result.warnings || [])].join("；");
    },
    [excalidrawAPI, swapBitmap],
  );

  const runCutFrame = useCallback(
    async (element, kind) => {
      let region;
      let imageDataUrl;
      if (kind === "bitmap" && !isTransformedBitmap(element)) {
        const file = (excalidrawAPI.getFiles?.() || {})[element.fileId];
        if (!file?.dataURL) throw new Error("找不到这张图片的数据，请重新导入后再试");
        imageDataUrl = file.dataURL;
        region = { x: element.x, y: element.y, width: element.width, height: element.height, angle: element.angle || 0 };
      } else {
        // 矢量（含导入 SVG）与裁剪 / 翻转过的图片：按画布外观导出白底位图，导出范围就是元素包围盒（已含旋转）
        const [minX, minY, maxX, maxY] = getCommonBounds([element]);
        const width = Math.max(maxX - minX, 1);
        const height = Math.max(maxY - minY, 1);
        const blob = await exportToBlob({
          elements: [element],
          files: excalidrawAPI.getFiles?.() || {},
          appState: {
            exportBackground: true,
            viewBackgroundColor: "#ffffff",
            exportWithDarkMode: false,
            exportScale: vectorExportScale(width, height),
          },
          exportPadding: 0,
          mimeType: "image/png",
        });
        imageDataUrl = await blobToDataUrl(blob);
        region = { x: minX, y: minY, width, height, angle: 0 };
      }
      const result = await callLocalOp({
        image_data_url: imageDataUrl,
        size: elementSizeMm(region),
        action: "add_cut_frame",
        offset_mm: DEFAULT_CUT_FRAME_OFFSET_MM,
      });
      // 回来后核对：删了就放弃；改了大小或角度也放弃；只是挪了位置就整体平移外框
      const current = liveElement(element.id);
      if (!current) throw new Error(GONE_MESSAGE);
      if (current.width !== element.width || current.height !== element.height || (current.angle || 0) !== (element.angle || 0)) {
        throw new Error("处理期间这个图形改了大小或角度，已放弃这次结果，请再点一次");
      }
      const moved = { ...region, x: region.x + current.x - element.x, y: region.y + current.y - element.y };
      const skeletons = cutFrameSkeletons(result.cut_frame, moved);
      if (skeletons.length === 0) throw new Error("没有算出外框");
      const added = convertToExcalidrawElements(skeletons);
      if (surfaceOnlyRef.current) {
        throw new Error(SURFACE_CUT_DISABLED_REASON);
      }
      const scene = excalidrawAPI.getSceneElements();
      const next = [...scene, ...added];
      const layersBefore = layersStateRef.current;
      let layers = layersBefore;
      const notes = [];
      // 画布原来没分层：外框要进切割层就得分层，先把已有图形都放进各自默认的雕刻层，免得它们变成“未归层、不雕刻”
      if (!resolveDrawLayersMembership(layersBefore, scene).hasAssignedLayers) {
        const placed = assignUnlayeredToDefaultLayers(layers, scene);
        layers = placed.state;
        if (placed.count > 0) notes.push(`画布改为分层加工：原有 ${placed.count} 个图形放进了默认的雕刻层，可在图层面板调整`);
      }
      const cut = assignElementsToDrawLayer(layers, next, added.map((el) => el.id), "cut", {
        surfaceOnlyMaterial: surfaceOnlyRef.current,
      });
      if (cut.error) {
        throw new Error(cut.error);
      }
      layers = cut.state;
      notes.push("外框放入「切割」图层");
      commit(next, { before: [], addedIds: added.map((el) => el.id), layersBefore, layersAfter: layers, label: "加切割外框" });
      return [`已加切割外框（外扩 ${DEFAULT_CUT_FRAME_OFFSET_MM} mm）`, ...notes, ...(result.warnings || [])].join("；");
    },
    [excalidrawAPI, liveElement, commit, layersStateRef],
  );

  /** B 路：把选中位图和一句话发给模型改图，结果按原包围盒原位替换（§2.3）。先确认模型已配好，再在第一次外发前确认（§2.5）。 */
  const runAiEdit = useCallback(
    async (element, instruction) => {
      const blocked = await aiEditBlockedReason();
      if (blocked) throw new Error(`${blocked}，请在顶栏「AI 生图」弹窗的「模型设置」里配置`);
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
      swapBitmap(
        element.id,
        element.fileId,
        output.image_data_url,
        (current) => fitInsideBox(current, output.width_px, output.height_px),
        (current) => ({ customData: { ...(current.customData || {}), moss_ai: { preset: result.preset } } }),
        "AI 改图",
      );
      return ["已按“" + instruction + "”改好并原位替换", ...(result.warnings || [])].join("；");
    },
    [excalidrawAPI, swapBitmap],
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
        setStatus(`${ACTION_LABELS[action]}失败：${error?.message || error}`);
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
    if (!excalidrawAPI || !aiEditUndoValid(snapshot, sceneRev, drawLayersKey(layersStateRef.current))) return;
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
