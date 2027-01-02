// 创作画板场景、表单与上次预览的本地存储 + 后端 `/api/draw/state` 持久化与恢复（#23 / #24）。
// 必须在 DrawPage 中紧接 useDrawBoardIO 之后、useDrawSelectionAiEdit 之前调用，6 个持久化 effect 彼此顺序不变；
// flushScene / persistLayersWithScene 保持普通函数并由同 hook 内无依赖 useEffect 刷新 flushSceneRef。
import { useCallback, useEffect, useRef, useState } from "react";
import { apiFetch, getJson, postJson } from "../../api/client.js";
import {
  isDrawReferenceElement,
  isTemporaryDrawReferenceElement,
} from "../../shared/engrave/drawReference.js";
import {
  DRAW_LAST_PREVIEW_KEY,
  DRAW_SCENE_KEY,
  drawSceneChanges,
  drawTempReferenceChanged,
  drawSceneToRestore,
  parseLastPreview,
  planDrawHydration,
  readStored,
  serializeDrawScene,
  serializeLastPreview,
  shouldApplyRestoredPreview,
  shouldPersistLastPreview,
  snapshotDrawScene,
  takePendingDrawScene,
  writeStored,
} from "./drawScenePersist.js";
import {
  DRAW_BACKEND_CONFIG_KEYS,
  hasSceneImageElements,
  safeBrowserStorage,
  selectedElementIds,
} from "../../shared/engrave/drawConnection.js";
import {
  normalizeDrawLayersState,
  pruneDeletedLayerElements,
} from "./drawLayers.js";
import {
  LAST_ACCEPTED_FINGERPRINT_KEY,
  applyPreviewFingerprintSuccess,
} from "../../shared/job/repeatSendGuard.js";
import { sanitizeSceneFiles } from "../../shared/engrave/svgImport.js";

const BACKEND_CONFIG_KEYS = DRAW_BACKEND_CONFIG_KEYS;
const CONFIG_KEYS = [...BACKEND_CONFIG_KEYS, "origin"];

export function useDrawScenePersistence({
  initialScene,
  excalidrawAPI,
  excalidrawApiRef,
  form,
  formRef,
  setForm,
  dirtyFormKeysRef,
  persistedRef,
  workflowId,
  setWorkflowId,
  previewSnap,
  setPreviewSnap,
  setResult,
  setRepeatSend,
  localSessionAcceptedRef,
  previewActionSeqRef,
  canvasElements,
  setCanvasElements,
  layersStateRef,
  setLayersState,
  clearedSceneRef,
  clearedLayersRef,
  setCanUndoClear,
  setSceneRev,
  setHasSceneImages,
  setSelectionKey,
  setStatus,
  setDrawSyncWarning,
  sceneDirtyRef,
  userViewportTouchedRef = null,
  applyHydratedMaterialForm,
}) {
  const [lastPreviewHydrated, setLastPreviewHydrated] = useState(false);
  const [canvasReady, setCanvasReady] = useState(false);
  const [sceneHydrated, setSceneHydrated] = useState(false);
  const appliedSceneRef = useRef(null);
  if (!appliedSceneRef.current) {
    appliedSceneRef.current = snapshotDrawScene(
      initialScene?.elements,
      initialScene?.appState,
      initialScene?.files,
      initialScene?.layers,
    );
  }
  const applyingRemoteSceneRef = useRef(false);
  const canvasReadyRef = useRef(false);
  const remoteHydratedRef = useRef(false);
  const pendingRemoteSceneRef = useRef(null);
  const formHydratedRef = useRef(false);
  const lastPersistedPreviewRef = useRef(undefined);
  const sanitizedFileIdsRef = useRef(new Set());

  const syncSceneHydrated = useCallback(() => {
    if (canvasReadyRef.current && remoteHydratedRef.current && !pendingRemoteSceneRef.current) {
      setSceneHydrated(true);
    }
  }, []);

  const syncDrawStateToBackend = (patch, { keepalive = false } = {}) => {
    if (!patch || typeof patch !== "object" || Object.keys(patch).length === 0) return;
    const body = JSON.stringify(patch);
    const useKeepalive = Boolean(keepalive && body.length <= 60_000);
    apiFetch("/api/draw/state", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json",
      },
      body,
      ...(useKeepalive ? { keepalive: true } : {}),
    })
      .then((res) => {
        if (keepalive) return;
        if (res.ok) {
          setDrawSyncWarning("");
          return;
        }
        // 局域网只读等 403 响应不打断用户，其余写入失败显式提示。
        if (res.status === 403) return;
        console.warn(`[draw-state] 后端保存返回 HTTP ${res.status}`);
        setDrawSyncWarning((prev) => prev || `画布已保存在本地浏览器，但同步到本机服务失败（HTTP ${res.status}）`);
      })
      .catch((error) => {
        if (keepalive) return;
        const msg = error instanceof Error ? error.message : String(error);
        console.warn(`[draw-state] 同步到本机服务失败: ${msg}`);
        setDrawSyncWarning((prev) => prev || "画布已保存在本地浏览器，但暂未同步到本机服务（请确认服务运行正常）");
      });
  };

  const applyRemoteSceneToBoard = useCallback((api, parsed) => {
    if (!api || !parsed) return false;
    const fileEntries = Object.values(parsed.files || {}).filter((item) => item && typeof item === "object");
    const restoredLayers = pruneDeletedLayerElements(
      normalizeDrawLayersState(parsed.layers),
      parsed.elements || [],
    );
    layersStateRef.current = restoredLayers;
    // 保留画布上已垫入的临时摄像头参考底图（置底），并与手动垫图共用单底图替换规则：
    // 若当前已有活跃临时底图，则过滤远端恢复场景中的旧参考底图，防止叠加两张半透明底图（修复 I13）。
    const liveTempRefs = (api.getSceneElements?.() || []).filter(
      (el) => el && !el.isDeleted && isTemporaryDrawReferenceElement(el),
    );
    const restoredElements = liveTempRefs.length > 0
      ? (parsed.elements || []).filter((el) => !isDrawReferenceElement(el))
      : (parsed.elements || []);
    const mergedElements = liveTempRefs.length > 0
      ? [...liveTempRefs, ...restoredElements]
      : restoredElements;
    // 恢复时 0.6 秒内排队的旧视图和同步触发的回调都不能写回去。
    pendingSceneRef.current = null;
    applyingRemoteSceneRef.current = true;
    try {
      if (fileEntries.length > 0) api.addFiles?.(fileEntries);
      const nextAppState = { ...parsed.appState, viewBackgroundColor: "transparent" };
      if (userViewportTouchedRef?.current) {
        delete nextAppState.scrollX;
        delete nextAppState.scrollY;
        delete nextAppState.zoom;
      }
      api.updateScene({ elements: mergedElements, appState: nextAppState });
      appliedSceneRef.current = snapshotDrawScene(
        api.getSceneElements(),
        api.getAppState(),
        api.getFiles(),
        restoredLayers,
      );
    } finally {
      applyingRemoteSceneRef.current = false;
    }
    setLayersState(restoredLayers);
    setCanvasElements(mergedElements);
    setSceneRev(appliedSceneRef.current.sceneRev);
    setHasSceneImages(hasSceneImageElements(parsed.elements));
    setStatus(
      parsed.filesDropped
        ? "已恢复上次的画布；插入的图片太大没有存进本机，需要重新插入"
        : "已恢复上次的画布",
    );
    return true;
  }, [layersStateRef, setCanvasElements, setHasSceneImages, setLayersState, setSceneRev, setStatus, userViewportTouchedRef]);

  // 画布保存：内容变化后 0.6 秒写入本机并同步后端；关窗口 / 页面隐藏前把还没写的补上
  const pendingSceneRef = useRef(null);
  const sceneSaveTimerRef = useRef(null);
  const flushScene = ({ keepalive = false } = {}) => {
    clearTimeout(sceneSaveTimerRef.current);
    sceneSaveTimerRef.current = null;
    const pending = pendingSceneRef.current;
    if (!pending) return;
    pendingSceneRef.current = null;
    const serialized = serializeDrawScene(
      pending.elements,
      pending.appState,
      pending.files,
      pending.layers ?? layersStateRef.current,
    );
    writeStored(safeBrowserStorage(), DRAW_SCENE_KEY, serialized);
    if (pending.syncRemote) syncDrawStateToBackend({ scene: serialized }, { keepalive });
  };
  const persistLayersWithScene = (nextLayers) => {
    layersStateRef.current = nextLayers;
    setLayersState(nextLayers);
    sceneDirtyRef.current = true;
    const api = excalidrawApiRef.current;
    const elements = api?.getSceneElements?.() || canvasElements;
    const appState = api?.getAppState?.() || {};
    const files = api?.getFiles?.() || {};
    appliedSceneRef.current = snapshotDrawScene(elements, appState, files, nextLayers);
    writeStored(safeBrowserStorage(), DRAW_SCENE_KEY, serializeDrawScene(elements, appState, files, nextLayers));
    pendingSceneRef.current = {
      elements,
      appState,
      files,
      layers: nextLayers,
      syncRemote: true,
    };
    clearTimeout(sceneSaveTimerRef.current);
    sceneSaveTimerRef.current = setTimeout(() => flushSceneRef.current(), 600);
  };
  const flushSceneRef = useRef(flushScene);
  useEffect(() => {
    flushSceneRef.current = flushScene;
  });

  useEffect(() => {
    const onHide = () => flushSceneRef.current({ keepalive: true });
    window.addEventListener("pagehide", onHide);
    window.addEventListener("beforeunload", onHide);
    return () => {
      window.removeEventListener("pagehide", onHide);
      window.removeEventListener("beforeunload", onHide);
      onHide();
    };
  }, []);

  useEffect(() => {
    if (initialScene?.filesDropped) {
      setStatus("已恢复上次的画布；插入的图片太大没有存进本机，需要重新插入");
    } else if (initialScene) {
      setStatus("已恢复上次的画布");
    }
  }, [initialScene, setStatus]);

  const applyPendingRemoteScene = useCallback((api) => {
    if (sceneDirtyRef.current) {
      pendingRemoteSceneRef.current = null;
      syncSceneHydrated();
      return false;
    }
    const pending = takePendingDrawScene(pendingRemoteSceneRef.current, {
      apiReady: Boolean(api), canvasReady: canvasReadyRef.current, sceneDirty: sceneDirtyRef.current,
    });
    if (!pending) return false;
    pendingRemoteSceneRef.current = null;
    const applied = applyRemoteSceneToBoard(api, pending);
    syncSceneHydrated();
    return applied;
  }, [applyRemoteSceneToBoard, sceneDirtyRef, syncSceneHydrated]);

  useEffect(() => {
    applyPendingRemoteScene(excalidrawAPI);
  }, [excalidrawAPI, applyPendingRemoteScene]);

  // 上次画布、表单与成功预览恢复（#23/#24）：从后端应用数据目录读取并与本地 localStorage 对齐；
  // 恢复查询返回前跳过清空存储，且用户期间新建/采纳预览时丢弃迟到的旧查询结果
  useEffect(() => {
    let cancelled = false;
    const storage = safeBrowserStorage();
    const restoreSeq = previewActionSeqRef.current;

    const restoreWorkflow = async (rawLastPreview) => {
      const stored = parseLastPreview(rawLastPreview);
      if (!stored) return;
      try {
        const res = await postJson("/api/workflow", { action: "status", workflow_id: stored.workflowId });
        const record = res.ok && res.data?.success ? res.data.result : null;
        if (
          !record?.workflow_id
          || !shouldApplyRestoredPreview({
            cancelled,
            requestSeq: restoreSeq,
            currentSeq: previewActionSeqRef.current,
          })
        ) {
          return;
        }
        setResult(res.data);
        setWorkflowId(stored.workflowId);
        setPreviewSnap(stored.snap);
        const fingerprint = record.draw_lab?.content_fingerprint || "";
        setRepeatSend((current) => applyPreviewFingerprintSuccess(current, fingerprint));
      } catch {
        // 忽略旧预览恢复请求失败
      }
    };

    (async () => {
      const localSceneRaw = readStored(storage, DRAW_SCENE_KEY);
      const localLastPreviewRaw = readStored(storage, DRAW_LAST_PREVIEW_KEY);
      const localFormSnapshot = {};
      for (const key of BACKEND_CONFIG_KEYS) {
        const storedVal = readStored(storage, `laserLab.${key}`);
        if (typeof storedVal === "string" && storedVal !== "") {
          localFormSnapshot[key] = storedVal;
        }
      }
      const localFingerprint = readStored(storage, LAST_ACCEPTED_FINGERPRINT_KEY) || "";

      let remoteState = null;
      try {
        const stateRes = await getJson("/api/draw/state");
        if (cancelled) return;
        if (stateRes.ok && stateRes.data?.success && stateRes.data.result) {
          remoteState = stateRes.data.result;
        }
      } catch {
        remoteState = null;
      }
      if (cancelled) return;

      if (typeof remoteState?.last_preview === "string") {
        lastPersistedPreviewRef.current = remoteState.last_preview;
      }

      const plan = planDrawHydration({
        remoteState,
        localSceneRaw: pendingSceneRef.current
          ? serializeDrawScene(
              pendingSceneRef.current.elements,
              pendingSceneRef.current.appState,
              pendingSceneRef.current.files,
              pendingSceneRef.current.layers ?? layersStateRef.current,
            )
          : readStored(storage, DRAW_SCENE_KEY) ?? localSceneRaw,
        localLastPreviewRaw,
        localForm: localFormSnapshot,
        localFingerprint,
        configKeys: BACKEND_CONFIG_KEYS,
        sceneDirty: sceneDirtyRef.current,
        dirtyFormKeys: dirtyFormKeysRef.current,
        previewActionSeq: previewActionSeqRef.current,
      });

      if (plan.sceneToApply !== null && !sceneDirtyRef.current) {
        writeStored(storage, DRAW_SCENE_KEY, plan.sceneToApply);
        pendingRemoteSceneRef.current = drawSceneToRestore(plan.sceneToApply);
        applyPendingRemoteScene(excalidrawApiRef.current);
      }

      if (Object.keys(plan.formUpdates).length > 0) {
        for (const [key, val] of Object.entries(plan.formUpdates)) {
          persistedRef.current[key] = val;
        }
        setForm((current) => {
          const next = { ...current };
          for (const [key, val] of Object.entries(plan.formUpdates)) {
            if (!dirtyFormKeysRef.current.has(key)) next[key] = val;
          }
          return next;
        });
        if ("material" in plan.formUpdates || "thickness_mm" in plan.formUpdates) {
          const mergedMat = !dirtyFormKeysRef.current.has("material") && "material" in plan.formUpdates
            ? plan.formUpdates.material
            : formRef.current.material;
          const mergedThick = !dirtyFormKeysRef.current.has("thickness_mm") && "thickness_mm" in plan.formUpdates
            ? plan.formUpdates.thickness_mm
            : formRef.current.thickness_mm;
          applyHydratedMaterialForm(mergedMat, mergedThick);
        }
      } else {
        for (const key of CONFIG_KEYS) {
          const raw = formRef.current[key];
          persistedRef.current[key] = typeof raw === "boolean" ? (raw ? "true" : "false") : String(raw ?? "");
        }
      }
      formHydratedRef.current = true;

      if (plan.fingerprintUpdate !== null && !localSessionAcceptedRef.current) {
        writeStored(storage, LAST_ACCEPTED_FINGERPRINT_KEY, plan.fingerprintUpdate);
        setRepeatSend((current) => ({
          ...current,
          lastAcceptedFingerprint: plan.fingerprintUpdate,
        }));
      }

      const initialPatch = { ...plan.backfill };
      if (dirtyFormKeysRef.current.size > 0) {
        const dirtyFormPatch = { ...(initialPatch.form || {}) };
        for (const key of dirtyFormKeysRef.current) {
          const raw = formRef.current[key];
          dirtyFormPatch[key] = typeof raw === "boolean" ? (raw ? "true" : "false") : String(raw ?? "");
        }
        initialPatch.form = dirtyFormPatch;
      }
      if (Object.keys(initialPatch).length > 0) {
        syncDrawStateToBackend(initialPatch);
      }

      remoteHydratedRef.current = true;
      syncSceneHydrated();

      await restoreWorkflow(plan.lastPreviewRaw);
      if (!cancelled) {
        setLastPreviewHydrated(true);
      }
    })();

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- 挂载恢复只随回调引用触发，其余为稳定的 ref / setter
  }, [applyPendingRemoteScene, applyHydratedMaterialForm]);

  useEffect(() => {
    if (!shouldPersistLastPreview({ workflowId, previewSnap, lastPreviewHydrated })) {
      return;
    }
    const serialized = workflowId && previewSnap ? serializeLastPreview(workflowId, previewSnap) : "";
    writeStored(safeBrowserStorage(), DRAW_LAST_PREVIEW_KEY, serialized);
    if (lastPersistedPreviewRef.current !== serialized) {
      lastPersistedPreviewRef.current = serialized;
      syncDrawStateToBackend({ last_preview: serialized });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- syncDrawStateToBackend 只依赖稳定 setter
  }, [workflowId, previewSnap, lastPreviewHydrated]);

  // 自动按需持久化修改过的配置键（非连接设置在换端口后也可恢复，设备连接只保存在当前浏览器）
  useEffect(() => {
    const storage = safeBrowserStorage();
    const backendPatch = {};
    for (const key of CONFIG_KEYS) {
      const raw = form[key];
      const val = typeof raw === "boolean" ? (raw ? "true" : "false") : String(raw ?? "");
      if (persistedRef.current[key] !== val) {
        persistedRef.current[key] = val;
        if (storage) {
          try {
            storage.setItem(`laserLab.${key}`, val);
          } catch {
            // 存储受限时保留内存态
          }
        }
        if (formHydratedRef.current && BACKEND_CONFIG_KEYS.includes(key)) {
          backendPatch[key] = val;
        }
      }
    }
    if (Object.keys(backendPatch).length > 0) {
      syncDrawStateToBackend({ form: backendPatch });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- persistedRef / formHydratedRef / syncDrawStateToBackend 保持原语义
  }, [form]);

  const handleExcalidrawChange = (elements, appState, files) => {
    if (applyingRemoteSceneRef.current) return;
    // 若通过 Excalidraw 内置图片工具或粘贴直接写入未清洗 SVG，异步就地替换为清洗后的版本（每个 fileId 仅处理一次，避免与 Excalidraw normalizeSVG 往复触发）
    if (files && typeof files === "object") {
      const unchecked = {};
      let hasUncheckedSvg = false;
      for (const [id, orig] of Object.entries(files)) {
        if (!orig || typeof orig !== "object" || sanitizedFileIdsRef.current.has(id)) continue;
        const isSvg = String(orig.mimeType || "").toLowerCase().includes("svg")
          || /^\s*data:\s*image\/svg\+xml\b/i.test(String(orig.dataURL || ""));
        if (!isSvg) continue;
        sanitizedFileIdsRef.current.add(id);
        // MOSS 自身经 extractSvgVectors 生成的矢量图已清洗，无需再写回
        if (id.startsWith("moss-svg-")) continue;
        unchecked[id] = orig;
        hasUncheckedSvg = true;
      }
      if (hasUncheckedSvg) {
        const cleanFiles = sanitizeSceneFiles(unchecked);
        const patched = Object.values(cleanFiles || {});
        if (patched.length > 0) {
          queueMicrotask(() => excalidrawApiRef.current?.addFiles?.(patched));
        }
      }
    }
    const prunedLayers = pruneDeletedLayerElements(layersStateRef.current, elements);
    if (prunedLayers !== layersStateRef.current) {
      layersStateRef.current = prunedLayers;
      setLayersState(prunedLayers);
    }
    const next = snapshotDrawScene(elements, appState, files, prunedLayers);
    // Excalidraw 先给 API，initialData 恢复后才发第一次 onChange。
    if (!canvasReadyRef.current) {
      canvasReadyRef.current = true;
      setCanvasReady(true);
      appliedSceneRef.current = next;
      setCanvasElements(elements);
      if (applyPendingRemoteScene(excalidrawApiRef.current)) return;
      syncSceneHydrated();
    }
    if (pendingRemoteSceneRef.current) return;
    const prevScene = appliedSceneRef.current;
    const changes = drawSceneChanges(prevScene, next);
    const tempRefChanged = drawTempReferenceChanged(prevScene, next);
    appliedSceneRef.current = next;
    if (changes.content) {
      sceneDirtyRef.current = true;
      setCanvasElements(elements);
    } else if (tempRefChanged) {
      // 临时 USB 参考底图增删需立即同步界面（如“移除底图”按钮），但不触发持久化或后端存档
      setCanvasElements(elements);
    }
    if (changes.content || changes.view) {
      pendingSceneRef.current = {
        elements,
        appState,
        files,
        layers: prunedLayers,
        syncRemote: changes.content || Boolean(pendingSceneRef.current?.syncRemote),
      };
      clearTimeout(sceneSaveTimerRef.current);
      sceneSaveTimerRef.current = setTimeout(() => flushSceneRef.current(), 600);
    }
    const nextRev = next.sceneRev;
    // 清空后又画了东西（或已恢复）：撤销清空作废
    if (clearedSceneRef.current && elements.some((el) => !el.isDeleted)) {
      clearedSceneRef.current = null;
      clearedLayersRef.current = null;
      setCanUndoClear(false);
    }
    setSceneRev((prev) => (prev === nextRev ? prev : nextRev));
    const nextHasImages = hasSceneImageElements(elements);
    setHasSceneImages((prev) => (prev === nextHasImages ? prev : nextHasImages));
    const nextSelection = selectedElementIds(appState).join(",");
    setSelectionKey((prev) => (prev === nextSelection ? prev : nextSelection));

  };

  return {
    lastPreviewHydrated,
    canvasReady,
    sceneHydrated,
    syncDrawStateToBackend,
    persistLayersWithScene,
    handleExcalidrawChange,
  };
}
