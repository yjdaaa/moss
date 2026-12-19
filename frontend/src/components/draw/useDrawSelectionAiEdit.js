// 创作画板底部选中浮条的动作（DA-05 / DA-12）：加粗 / 变细线条、去杂点、加切割外框、一句话 AI 改图，以及「撤回本次修改」。
// 矢量直接改线宽；位图与切割外框调 POST /api/draw/local-op（laser-core 纯算法，不联网、不需要开启 AI）；
// 未命中短句时用文本模型解析 1～3 个本地动作；只有位图能回退到云端语义重绘，首次发图前确认。
// 撤回（§1.6）：所有改动只经 commit() 用 captureUpdate IMMEDIATELY 写进 Excalidraw 原生撤销栈（Cmd/Ctrl+Z 可找回元素），
// 同时自存一份“改动前元素 + 图层”快照给浮条的撤回按钮用；之后画布或图层又变了就作废。
// 异步请求回来后按 id 重新取元素：已删除或换了图就放弃结果，只是挪了位置就跟着新位置走。
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  CaptureUpdateAction,
  convertToExcalidrawElements,
  exportToBlob,
  getCommonBounds,
  newElementWith,
} from "@excalidraw/excalidraw";
import { getJson, postJson } from "../../api/client.js";
import { showConfirm } from "../../appDialog.js";
import {
  aiProviderErrorCode,
  buildExpectedEditTarget,
  buildRegistryEditConsentKey,
  cancelDrawAiRequest,
  formatScopeDisplay,
  generateDrawAiRequestId,
  isDrawAiTargetChanged,
} from "../../aiProviders.js";
import { drawAiErrorMessage, drawAiProvider, DRAW_AI_LAYER_LABELS } from "../../drawAiGenerate.js";
import { blobToDataUrl } from "./useDrawBoardIO.js";
import { computeSceneRevision, selectedElementIds } from "../../drawConnection.js";
import {
  assignElementsToDrawLayer,
  resolveDrawLayersMembership,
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
  scaledElementGeometry,
  thickerStrokeWidth,
  thinnerStrokeWidth,
  validateDrawAiActions,
  vectorExportScale,
} from "../../drawAiEdit.js";

const ACTION_LABELS = {
  thicken: "加粗线条",
  thin: "变细线条",
  denoise: "去杂点",
  cut_frame: "加切割外框",
  move_to_layer: "移动图层",
  scale_to_mm: "调整尺寸",
  ai_edit: "云端语义重绘",
  parse: "解析指令",
};

async function confirmImageUpload(status, instruction, { forcePrompt = false } = {}) {
  const settings = status?.settings || {};
  const editCh = status?.draw_edit;
  const isRegistry = editCh?.binding_mode === "registry_ref";
  let key = "";
  let service = "";
  if (isRegistry) {
    key = buildRegistryEditConsentKey(editCh);
    if (!key) throw new Error("无法识别目标服务的协议与绑定范围，已中止上传图片");
    const scopeText = formatScopeDisplay(editCh.binding_scope);
    const label = editCh.provider_name || editCh.provider_id || editCh.protocol;
    service = scopeText ? `${label}（${scopeText}）` : label;
  } else {
    const provider = drawAiProvider(settings.provider);
    const baseUrl = (settings.base_url || provider.baseUrl).trim().replace(/\/+$/, "");
    // 旧确认只适用于原来的 OpenRouter 默认服务，切换协议或自定义中转需单独确认。
    key = provider.id === "openrouter" && baseUrl === provider.baseUrl
      ? AI_EDIT_CONSENT_KEY
      : `${AI_EDIT_CONSENT_KEY}:${provider.id}:${baseUrl}`;
    service = baseUrl === provider.baseUrl ? provider.label : `${provider.label}（${new URL(baseUrl).host}）`;
  }
  if (!forcePrompt) {
    try {
      if (globalThis.localStorage?.getItem(key) === "1") return true;
    } catch {
      // 无法读存储时仍需本次确认
    }
  }
  const driftPrefix = forcePrompt ? "目标 AI 服务配置刚发生变化，请重新确认：" : "";
  const ok = await showConfirm(
    `${driftPrefix}会把选中的图片和“${instruction}”发给 ${service} 进行云端语义重绘，按模型计费。本机下次使用同一服务时不再询问。继续吗？`,
    { title: forcePrompt ? "目标服务已变更，请重新确认" : "把图片发给 AI 修改", tone: "warning", confirmText: "发送并修改", cancelText: "取消" },
  );
  if (!ok) return false;
  try {
    globalThis.localStorage?.setItem(key, "1");
  } catch {
    // 存不下就下次再问
  }
  return true;
}

function loadImageSize(dataURL) {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => resolve({ width: img.naturalWidth, height: img.naturalHeight });
    img.onerror = () => resolve({ width: 0, height: 0 });
    img.src = dataURL;
  });
}

function newFileId() {
  return `moss-ai-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

async function callDrawOp(body, route = "/api/draw/local-op", timeoutMs = 60_000) {
  const res = await postJson(route, body, { timeoutMs });
  const data = res.data || {};
  if (!res.ok || !data.success) {
    throw new Error((typeof data.result === "string" && data.result) || `HTTP ${res.status}`);
  }
  return data.result;
}

const CANCELLED_MESSAGE = "已取消等待（云端已受理的异步生图可能仍计费）";

async function resolveInstruction(selection, element, instruction, surfaceOnlyMaterial, setStatus, trackReq) {
  setStatus("正在读取模型设置…");
  const res = await trackReq.fetchSettings();
  if (trackReq.isCancelled() || !res) {
    return { route: "cancelled" };
  }
  const status = res.ok && res.data?.success ? res.data.result : null;
  const settings = status?.settings;
  const legacyEnabled = Boolean(settings?.enabled && status.has_key);
  const textCh = status?.draw_text;
  let shouldParse = false;
  if (settings?.enabled) {
    if (textCh && typeof textCh === "object" && typeof textCh.readiness === "string") {
      // 四态语义（PR-06）：draw_text 已配置但停用或失效时必须立即报错中止，严禁静默穿透到付费重绘 ai-edit
      if (textCh.readiness === "disabled" || textCh.readiness === "invalid") {
        throw new Error(textCh.reason || "画板文本解析模型已停用或配置失效，已中止请求，不会自动改走付费重绘");
      }
      shouldParse = textCh.readiness === "ready";
    } else {
      shouldParse = legacyEnabled && Boolean(settings.svg_model?.trim());
    }
  }
  let result;
  if (shouldParse) {
    if (trackReq.isCancelled()) {
      return { route: "cancelled" };
    }
    setStatus("正在用文本模型解析指令…");
    const size = elementSizeMm(element);
    const req = trackReq.start();
    if (req.cancelled) {
      return { route: "cancelled" };
    }
    let response;
    try {
      response = await postJson("/api/draw/ai-parse-instruction", {
        instruction,
        is_bitmap: selection.kind === "bitmap",
        current_width_mm: size.width_mm,
        current_height_mm: size.height_mm,
        surface_only_material: surfaceOnlyMaterial,
        request_id: req.requestId,
      }, { timeoutMs: 20_000, signal: req.controller.signal });
    } finally {
      trackReq.clear(req);
    }
    if (trackReq.isCancelled() || req.cancelled || (response.status === 409 && aiProviderErrorCode(response) === "draw_ai_cancelled")) {
      return { route: "cancelled" };
    }
    if (!response.ok || !response.data?.success) {
      throw new Error(drawAiErrorMessage(response));
    }
    result = response.data.result;
    if (result?.route === "local") return result;
    if (result?.route !== "semantic_edit") {
      throw new Error("模型没有返回有效的微调指令，未发起重绘，请换个说法重试");
    }
  }
  if (trackReq.isCancelled()) {
    return { route: "cancelled" };
  }
  if (selection.actions.ai_edit) throw new Error(selection.actions.ai_edit);
  if (!settings) throw new Error("读不到 AI 模型设置");
  if (!settings.enabled) {
    throw new Error("AI 生图还没开启，请在顶栏「AI 生图」弹窗的「模型设置」里配置");
  }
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
  return { route: "semantic_edit", settings, status };
}

function buildSemanticEditBody(element, instruction, status, file, requestId) {
  const settings = status?.settings || {};
  const body = {
    image_data_url: file.dataURL,
    instruction,
    size: elementSizeMm(element),
    request_id: requestId,
  };
  const expectedTarget = buildExpectedEditTarget(status);
  if (expectedTarget) {
    body.expected_target = expectedTarget;
  } else {
    const provider = drawAiProvider(settings.provider);
    body.expected_provider = provider.id;
    body.expected_base_url = settings.base_url || provider.baseUrl;
  }
  const preset = element.customData?.moss_ai?.preset;
  if (["line_art", "woodcut", "photo_engrave"].includes(preset)) body.preset = preset;
  return body;
}

async function prepareSemanticEdit(element, instruction, status, file, setStatus, trackReq) {
  const sendOnce = async (currentStatus) => {
    if (trackReq.isCancelled()) {
      return { res: null, req: { cancelled: true } };
    }
    const req = trackReq.start();
    if (req.cancelled) {
      return { res: null, req };
    }
    try {
      const res = await postJson(
        "/api/draw/ai-edit",
        buildSemanticEditBody(element, instruction, currentStatus, file, req.requestId),
        { timeoutMs: 120_000, signal: req.controller.signal },
      );
      return { res, req };
    } finally {
      trackReq.clear(req);
    }
  };
  let { res, req } = await sendOnce(status);
  if (trackReq.isCancelled() || req.cancelled || (res?.status === 409 && aiProviderErrorCode(res) === "draw_ai_cancelled")) {
    return { cancelled: true, cancelledMessage: CANCELLED_MESSAGE };
  }
  // 断言 A06：后端检测到协议/源站/租户路径/账本版本漂移返回 409 draw_ai_target_changed，刷新配置并强制重弹确认
  if (isDrawAiTargetChanged(res)) {
    setStatus("目标 AI 服务已变化，正在刷新配置并重新确认…");
    const refreshed = await trackReq.fetchSettings();
    if (trackReq.isCancelled() || !refreshed) {
      return { cancelled: true, cancelledMessage: "已取消，没有发送图片" };
    }
    const freshStatus = refreshed.ok && refreshed.data?.success ? refreshed.data.result : null;
    if (!freshStatus?.settings?.enabled) {
      throw new Error("AI 生图已关闭，已中止发送图片");
    }
    const freshText = freshStatus.draw_text;
    if (freshText && (freshText.readiness === "disabled" || freshText.readiness === "invalid")) {
      throw new Error(freshText.reason || "画板文本解析模型已停用或配置失效，已中止请求，不会自动改走付费重绘");
    }
    if (freshStatus.draw_edit && freshStatus.draw_edit.readiness !== "ready") {
      throw new Error(freshStatus.draw_edit.reason || "目标改图模型当前不可用，已中止发送图片");
    }
    const confirmed = await confirmImageUpload(freshStatus, instruction, { forcePrompt: true });
    if (trackReq.isCancelled() || !confirmed) return { cancelled: true };
    setStatus("正在进行云端语义重绘…");
    ({ res, req } = await sendOnce(freshStatus));
    if (trackReq.isCancelled() || req.cancelled || (res?.status === 409 && aiProviderErrorCode(res) === "draw_ai_cancelled")) {
      return { cancelled: true, cancelledMessage: CANCELLED_MESSAGE };
    }
  }
  const data = res.data || {};
  if (!res.ok || !data.success) {
    throw new Error((typeof data.result === "string" && data.result) || `HTTP ${res.status}`);
  }
  const edited = data.result;
  const output = edited.output;
  if (output?.kind !== "bitmap" || !output.image_data_url) throw new Error("模型没有返回图片");
  return {
    cancelled: false,
    updates: {
      ...fitInsideBox(element, output.width_px, output.height_px),
      customData: { ...element.customData, moss_ai: { preset: edited.preset } },
    },
    dataURL: output.image_data_url,
    frames: [],
    notes: ["已走云端语义重绘，原位置已更新", ...(edited.warnings || [])],
  };
}

function checkedElement(api, original) {
  const current = api.getSceneElements().find((el) => el.id === original.id && !el.isDeleted);
  if (!current || current.fileId !== original.fileId) throw new Error("处理期间这个图形被删除或换了图，已放弃这次结果");
  if (["type", "width", "height", "angle", "strokeWidth", "points", "text", "crop", "scale"].some((key) => current[key] !== original[key])) {
    throw new Error("处理期间这个图形已改变，已放弃这次结果，请重试");
  }
  return current;
}

async function prepareCutFrame(element, kind, files, dataURL, step) {
  let region = element;
  if (kind !== "bitmap" || isTransformedBitmap(element)) {
    // 裁剪、翻转及矢量按画布外观导出，包围盒已含旋转。
    const [minX, minY, maxX, maxY] = getCommonBounds([element]);
    const width = Math.max(maxX - minX, 1);
    const height = Math.max(maxY - minY, 1);
    const blob = await exportToBlob({
      elements: [element],
      files,
      appState: {
        exportBackground: true,
        viewBackgroundColor: "#ffffff",
        exportWithDarkMode: false,
        exportScale: vectorExportScale(width, height),
      },
      exportPadding: 0,
      mimeType: "image/png",
    });
    dataURL = await blobToDataUrl(blob);
    region = { x: minX, y: minY, width, height, angle: 0 };
  }
  const offset = step.offset_mm ?? DEFAULT_CUT_FRAME_OFFSET_MM;
  const result = await callDrawOp({
    image_data_url: dataURL,
    size: elementSizeMm(region),
    action: "add_cut_frame",
    offset_mm: offset,
    ...(step.hang_hole ? { hang_hole_diameter_mm: 4 } : {}),
  });
  const skeletons = cutFrameSkeletons(result.cut_frame, region);
  if (skeletons.length === 0) throw new Error("没有算出外框");
  const message = `已加切割外框（外扩 ${offset} mm${step.hang_hole ? "，带挂孔" : ""}）`;
  return { skeletons, notes: [message, ...(result.warnings || [])] };
}

/** 后续步骤使用前一步的几何和像素，所有步骤成功前不写画布、文件或图层。 */
async function prepareLocalEdits(original, kind, actions, files, surfaceOnly) {
  validateDrawAiActions(actions, original, surfaceOnly);
  const draft = { updates: {}, frames: [], notes: [] };
  let dataURL = files[original.fileId]?.dataURL;
  let pixels;
  for (const step of actions) {
    const element = { ...original, ...draft.updates };
    const reason = resolveDrawAiSelection([element], [element.id], { surfaceOnlyMaterial: surfaceOnly }).actions[step.action];
    if (reason) throw new Error(reason);
    if (step.action === "move_to_layer") {
      draft.layer = step.layer;
      draft.notes.push(`已移到${DRAW_AI_LAYER_LABELS[step.layer]}层`);
      continue;
    }
    if (step.action === "scale_to_mm") {
      Object.assign(draft.updates, scaledElementGeometry(element, step));
      const dimensions = [];
      if (step.width_mm) dimensions.push(`宽 ${step.width_mm} mm`);
      if (step.height_mm) dimensions.push(`高 ${step.height_mm} mm`);
      draft.notes.push(`已调整尺寸（${dimensions.join("，")}）`);
      continue;
    }
    if (kind === "bitmap" && !dataURL) throw new Error("找不到这张图片的数据，请重新导入后再试");
    if (step.action === "cut_frame") {
      const frame = await prepareCutFrame(element, kind, files, dataURL, step);
      draft.frames.push(...frame.skeletons);
      draft.notes.push(...frame.notes);
      continue;
    }
    const thin = step.action === "thin";
    if (kind === "vector") {
      draft.updates.strokeWidth = thin ? thinnerStrokeWidth(element.strokeWidth) : thickerStrokeWidth(element.strokeWidth);
    } else {
      const size = elementSizeMm(element);
      pixels ??= await loadImageSize(dataURL);
      const body = { image_data_url: dataURL, size, action: step.action };
      if (step.action !== "denoise") body.radius_px = bitmapThickenRadiusPx(pixels.width, size.width_mm);
      const result = await callDrawOp(body);
      const bitmap = result.bitmap;
      if (!bitmap?.image_data_url) throw new Error("后端没有返回处理后的图片");
      const nextPx = { width: bitmap.width_px, height: bitmap.height_px };
      Object.assign(draft.updates, resizedBitmapGeometry(element, pixels, nextPx));
      pixels = nextPx;
      dataURL = bitmap.image_data_url;
      draft.dataURL = dataURL;
      if (step.action === "denoise") draft.notes.push(`已去掉 ${result.stats?.removed_island_count || 0} 处杂点`);
      draft.notes.push(...(result.warnings || []));
    }
    if (step.action !== "denoise") draft.notes.push(thin ? "线条已变细" : "线条已加粗");
  }
  return draft;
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
  const activeRunRef = useRef(null);

  const cancelActive = useCallback(() => {
    const run = activeRunRef.current;
    if (!run || !run.cancellable) return;
    const req = run.req;
    run.cancelled = true;
    run.req = null;
    activeRunRef.current = null;
    run.fetchController?.abort();
    run.fetchController = null;
    if (req) {
      req.cancelled = true;
      req.controller.abort();
    }
    setWorking("");
    setStatus(req ? CANCELLED_MESSAGE : "已取消，没有发送请求");
    if (req?.requestId) {
      void cancelDrawAiRequest(req.requestId);
    }
  }, [setStatus]);

  useEffect(() => () => {
    const run = activeRunRef.current;
    if (!run) return;
    const req = run.req;
    run.cancelled = true;
    run.req = null;
    activeRunRef.current = null;
    run.fetchController?.abort();
    run.fetchController = null;
    if (req) {
      req.cancelled = true;
      req.controller.abort();
      if (req.requestId) {
        void cancelDrawAiRequest(req.requestId);
      }
    }
  }, []);

  const selection = useMemo(() => {
    const appState = excalidrawAPI?.getAppState?.();
    const elements = excalidrawAPI?.getSceneElements?.() || canvasElements;
    return resolveDrawAiSelection(elements, selectedElementIds(appState), { surfaceOnlyMaterial });
    // selectionKey / canvasElements 变化时重算（appState 不是 React 状态）
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [excalidrawAPI, canvasElements, selectionKey, surfaceOnlyMaterial]);

  const canUndo = aiEditUndoValid(undo, sceneRev, drawLayersKey(layersStateRef.current));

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

  const applyEdits = useCallback(
    (original, draft, label) => {
      const current = checkedElement(excalidrawAPI, original);
      const dx = current.x - original.x;
      const dy = current.y - original.y;
      const { updates, frames, notes, layer, dataURL } = draft;
      if (updates.x != null) updates.x += dx;
      if (updates.y != null) updates.y += dy;
      if (dataURL) Object.assign(updates, { fileId: newFileId(), status: "saved" });
      const scene = excalidrawAPI.getSceneElements();
      const added = frames.length
        ? convertToExcalidrawElements(frames.map((line) => ({ ...line, x: line.x + dx, y: line.y + dy })))
        : [];
      const addedIds = added.map((el) => el.id);
      const edited = newElementWith(current, updates);
      const next = scene.map((el) => el.id === current.id ? edited : el).concat(added);
      const layersBefore = layersStateRef.current;
      let layers = layersBefore;
      if ((layer || added.length) && !resolveDrawLayersMembership(layers, scene).hasAssignedLayers) {
        const placed = assignUnlayeredToDefaultLayers(layers, scene);
        layers = placed.state;
        if (placed.count > 0) notes.push("画布已分层，其他图形放进了默认的雕刻层");
      }
      const assign = (ids, target) => {
        const result = assignElementsToDrawLayer(layers, next, ids, target, { surfaceOnlyMaterial: surfaceOnlyRef.current });
        if (result.error) throw new Error(result.error);
        layers = result.state;
      };
      if (layer) assign([current.id], layer);
      if (added.length) {
        assign(addedIds, "cut");
        notes.push("外框放入「切割」图层");
      }
      if (dataURL) excalidrawAPI.addFiles([{ id: updates.fileId, dataURL, mimeType: "image/png", created: Date.now() }]);
      commit(next, { before: edited === current ? [] : [current], addedIds, layersBefore, layersAfter: layers, label });
      setStatus(`${notes.join("；")}。不满意可点「撤回本次修改」`);
    },
    [excalidrawAPI, layersStateRef, commit, setStatus],
  );

  const runAction = useCallback(
    async (action, parsed = { action }) => {
      if (!excalidrawAPI || working || activeRunRef.current || selection.mode !== "single") return;
      const { kind } = selection;
      // Excalidraw 可能原地改坐标，保留请求发起时的几何。
      const element = { ...selection.element };
      const { instruction } = parsed;
      let actions = [parsed];
      let label = ACTION_LABELS[action];
      const run = {
        cancelled: false,
        cancellable: action === "ai_edit",
        req: null,
        fetchController: null,
      };
      activeRunRef.current = run;
      const isCancelled = () => run.cancelled || activeRunRef.current !== run;
      const setRunStatus = (msg) => {
        if (!isCancelled()) setStatus(msg);
      };
      setWorking(action === "ai_edit" ? "parse" : action);
      try {
        if (kind === "other") throw new Error("这个元素不能微调");
        if (action === "ai_edit") {
          const trackReq = {
            isCancelled,
            fetchSettings: async () => {
              if (isCancelled()) return null;
              const controller = new AbortController();
              run.fetchController = controller;
              try {
                return await getJson("/api/draw/ai-settings", {
                  timeoutMs: 15_000,
                  signal: controller.signal,
                });
              } finally {
                if (run.fetchController === controller) {
                  run.fetchController = null;
                }
              }
            },
            start: () => {
              const req = {
                requestId: generateDrawAiRequestId(),
                controller: new AbortController(),
                cancelled: false,
              };
              if (isCancelled()) {
                req.cancelled = true;
                req.controller.abort();
                return req;
              }
              run.req = req;
              return req;
            },
            clear: (req) => {
              if (run.req === req) {
                run.req = null;
              }
            },
          };
          label = ACTION_LABELS.parse;
          const result = await resolveInstruction(selection, element, instruction, surfaceOnlyRef.current, setRunStatus, trackReq);
          if (isCancelled()) return;
          if (result.route === "cancelled") {
            setRunStatus(CANCELLED_MESSAGE);
            return;
          }
          checkedElement(excalidrawAPI, element);
          if (result.route === "semantic_edit") {
            const file = excalidrawAPI.getFiles()[element.fileId];
            if (!file?.dataURL) throw new Error("找不到这张图片的数据，请重新导入后再试");
            if (isCancelled()) return;
            if (!await confirmImageUpload(result.status, instruction)) {
              setRunStatus("已取消，没有发送图片");
              return;
            }
            if (isCancelled()) return;
            checkedElement(excalidrawAPI, element);
            label = ACTION_LABELS.ai_edit;
            setWorking("ai_edit");
            setRunStatus("正在进行云端语义重绘…");
            const draft = await prepareSemanticEdit(element, instruction, result.status, file, setRunStatus, trackReq);
            if (isCancelled()) return;
            if (draft.cancelled) {
              setRunStatus(draft.cancelledMessage || "已取消，没有发送图片");
              return;
            }
            applyEdits(element, draft, label);
            return;
          }
          actions = result.actions;
          label = "一句话微调";
        }
        if (isCancelled()) return;
        run.cancellable = false;
        setWorking(actions?.length === 1 ? actions[0].action : "local");
        setRunStatus(`正在${label}…`);
        const draft = await prepareLocalEdits(element, kind, actions, excalidrawAPI.getFiles(), surfaceOnlyRef.current);
        if (isCancelled()) return;
        applyEdits(element, draft, label);
      } catch (error) {
        if (!isCancelled()) {
          setStatus(`${label}失败：${error?.message || error}`);
        }
      } finally {
        if (activeRunRef.current === run) {
          activeRunRef.current = null;
          setWorking("");
        }
      }
    },
    [excalidrawAPI, working, selection, setStatus, applyEdits],
  );

  const runInstruction = useCallback(
    (text) => {
      const parsed = parseDrawAiInstruction(text);
      if (parsed) return runAction(parsed.action, parsed);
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
    cancelActive,
    undoLast,
    commitWithUndo: commit,
  };
}
