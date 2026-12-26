import React, { useCallback, useEffect, useRef, useState } from "react";
import "@excalidraw/excalidraw/index.css";
import { DrawTools } from "../features/draw/DrawTools.jsx";
import { DrawBar, DrawPanels } from "../features/draw/DrawWorkspace.jsx";
import { DrawSelectionAiBar } from "../components/draw/DrawSelectionAiBar.jsx";
import { materialLook } from "../materials/materialLook.js";
import "../features/draw/draw.css";
import {
  DRAW_SCENE_KEY,
  parseDrawScene,
  readStored,
} from "../drawScenePersist.js";
import { summaryAllowsConfirmSend } from "../jobSummaryView.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import {
  requiresMovedMaterialAcknowledgement,
  setMovedMaterialAcknowledged,
} from "../repeatSendGuard.js";
import { showEstopResult } from "../appDialog.js";
import { connectedEstopTarget, drawEstopContexts, estopResultTargets } from "../globalEstop.js";
import { usePageEmergencyStop } from "../usePageEstop.js";
import { applyImagePreset } from "../qualityPresets.js";
import {
  MACHINE_FEATURES_EVENT,
  connectionSummaryView,
  resolveAirAssistCapability,
  resolveSoftLimitSendWarning,
} from "../deviceConnection.js";
import { useLaserMachineCalibration } from "../useLaserMachineCalibration.js";
import { isDrawReferenceElement } from "../drawReference.js";
import { isDrawJobActive } from "../components/draw/DrawSendCard.jsx";
import { DrawBoardCanvas } from "../components/draw/DrawBoardCanvas.jsx";
import { SendConfirmDialog } from "../components/draw/SendConfirmDialog.jsx";
import { useDrawBoardIO } from "../components/draw/useDrawBoardIO.js";
import { useDrawMaterials } from "../components/draw/useDrawMaterials.js";
import { useDrawScenePersistence } from "../components/draw/useDrawScenePersistence.js";
import { AiGenerateModal } from "../components/draw/AiGenerateModal.jsx";
import { effectiveDrawAiRasterPxPerMm } from "../drawAiGenerate.js";
import { useDrawSelectionAiEdit } from "../components/draw/useDrawSelectionAiEdit.js";
import { useDrawStatus } from "../features/draw/useDrawStatus.js";
import { useDrawForm } from "../features/draw/useDrawForm.js";
import { useDrawClear } from "../features/draw/useDrawClear.js";
import { useAutoDrawDraft } from "../features/draw/useAutoDrawDraft.js";
import { useDrawPreview } from "../features/draw/useDrawPreview.js";
import { useDrawJob } from "../features/draw/useDrawJob.js";
import { useDrawFraming } from "../features/draw/useDrawFraming.js";
import { useDrawAdoption } from "../features/draw/useDrawAdoption.js";
import { placeAiResultOnCanvas } from "../features/draw/drawAiPlace.js";
import {
  assignElementsToDrawLayer,
  clearDrawLayerElements,
  normalizeDrawLayersState,
  pruneDeletedLayerElements,
  removeElementsFromDrawLayers,
  resetDrawLayerParams,
  resolveDrawLayersMembership,
  resolveEngraveLayerVectorStyle,
  resolveLayerAssignmentButtons,
} from "../drawLayers.js";
import {
  selectedElementIds,
  computeSceneRevision,
  drawIsCut,
  effectiveDrawVectorStyle,
  drawTargetLabel,
  drawTargetReady,
  hasSceneImageElements,
  isSerial,
  safeBrowserStorage,
} from "../drawConnection.js";

export function DrawPage({
  onOpenTwin,
  onOpenTwinHistory,
  active = true,
  connectionStatus = null,
  setConnectionStatus = null,
  onOpenConnection = null,
  activeJobs = [],
  dryRunStatus = null,
  aiSlotJump = null,
  onAiSlotJumpHandled = null,
}) {
  // r49：关掉 MOSS 再打开也接着画——上次的画布（含插入的图片，超量时只存图形）从本机存储恢复
  const [initialScene] = useState(() => parseDrawScene(readStored(safeBrowserStorage(), DRAW_SCENE_KEY)));
  const [excalidrawAPI, setExcalidrawAPI] = useState(null);
  const {
    form,
    formRef,
    setForm,
    updateForm,
    handleThicknessSelectChange,
    dirtyFormKeysRef,
    engraveRoute,
    setEngraveRoute,
    engraveRouteSaving,
    engraveRouteReadOnly,
    drawMode,
    customParams,
    setCustomParams,
    customPower,
    setCustomPower,
    customFeed,
    setCustomFeed,
    customPasses,
    setCustomPasses,
    selectedOnly,
    setSelectedOnly,
  } = useDrawForm();
  const { status, statusSticky, setStatus } = useDrawStatus();
  const [drawSyncWarning, setDrawSyncWarning] = useState("");
  const [sceneRev, setSceneRev] = useState(() => computeSceneRevision(initialScene?.elements));
  const {
    fillSettings,
    updateFillSettings,
    materialLayer,
    materialApplied,
    applyRecommendationLayer,
    clearRecommendationLayer,
    saveLayerOptionsToMaterial,
    effectiveWorkspaceLimits,
    maxWidthMm,
    maxHeightMm,
    canEditProfiles,
    resetManualLimits: handleResetManualLimits,
    motionPayload,
    framingShape,
    handleFramingShapeChange,
  } = useLaserMachineCalibration(form);
  const [selectionKey, setSelectionKey] = useState("");
  const [hasSceneImages, setHasSceneImages] = useState(() => hasSceneImageElements(initialScene?.elements));
  const [canvasElements, setCanvasElements] = useState(() => initialScene?.elements || []);
  const [layersState, setLayersState] = useState(() =>
    pruneDeletedLayerElements(normalizeDrawLayersState(initialScene?.layers), initialScene?.elements || []),
  );
  const layersStateRef = useRef(layersState);
  layersStateRef.current = layersState;
  const [featuresTick, setFeaturesTick] = useState(0);
  useEffect(() => {
    const onFeatures = () => setFeaturesTick((n) => n + 1);
    window.addEventListener(MACHINE_FEATURES_EVENT, onFeatures);
    return () => {
      window.removeEventListener(MACHINE_FEATURES_EVENT, onFeatures);
    };
  }, []);
  const layersMembership = resolveDrawLayersMembership(layersState, canvasElements);
  const hasAssignedLayers = layersMembership.hasAssignedLayers;
  const [layersPanelOpen, setLayersPanelOpen] = useState(() => hasAssignedLayers);
  const excalidrawApiRef = useRef(null);
  const syncDrawStateToBackendRef = useRef(null);
  const previewSinkRef = useRef({});
  const setFramingNoteProxy = useCallback((v) => previewSinkRef.current.setFramingNote?.(v), []);
  const setJobStatusUnknownProxy = useCallback((v) => previewSinkRef.current.setJobStatusUnknown?.(v), []);
  const setConfirmOpenProxy = useCallback((v) => previewSinkRef.current.setConfirmOpen?.(v), []);
  const setRepeatSendProxy = useCallback((v) => previewSinkRef.current.setRepeatSend?.(v), []);
  const prevHasAssignedRef = useRef(hasAssignedLayers);
  useEffect(() => {
    if (hasAssignedLayers && !prevHasAssignedRef.current) {
      setLayersPanelOpen(true);
    }
    prevHasAssignedRef.current = hasAssignedLayers;
  }, [hasAssignedLayers]);
  const selectedIdsList = selectionKey ? selectionKey.split(",").filter(Boolean) : [];
  void featuresTick;
  const airCapability = resolveAirAssistCapability(form, connectionStatus);
  const connectionStatusRef = useRef(connectionStatus);
  connectionStatusRef.current = connectionStatus;
  const persistedRef = useRef({});
  const importInputRef = useRef(null);
  const importSvgInputRef = useRef(null);
  const boardStageRef = useRef(null);
  const sceneDirtyRef = useRef(false);
  const localSessionAcceptedRef = useRef(false);
  const {
    clearedSceneRef,
    clearedLayersRef,
    canUndoClear,
    setCanUndoClear,
    clearCanvas,
    undoClearCanvas,
  } = useDrawClear({
    excalidrawAPI,
    layersStateRef,
    setLayersState,
    sceneDirtyRef,
    setCanvasElements,
    setHasSceneImages,
    setStatus,
  });

  const vectorRasterFallback = !hasAssignedLayers && drawMode === "vector" && hasSceneImages;
  const engraveLayerStyle = resolveEngraveLayerVectorStyle(form.vector_style);
  const [aiGenerateOpen, setAiGenerateOpen] = useState(false);

  // 全局「模型与密钥」抽屉点击画板槽位时打开 AI 生图并展开对应原地配置区
  useEffect(() => {
    if (!aiSlotJump?.slotId) return;
    setAiGenerateOpen(true);
  }, [aiSlotJump?.slotId, aiSlotJump?.nonce]);
  const {
    materialLibrary,
    materialMode,
    isSurfaceOnlyLibMat,
    materialSelectValue,
    materialRefreshBusy,
    recPowerPct,
    recFeedMpm,
    recPasses,
    recPixelSizeMm,
    hasRec,
    recParamSource,
    layerRecs,
    bumpRecRefresh,
    applyHydratedMaterialForm,
    refreshMaterialLibrary,
    handleMaterialSelectChange,
    handleReturnToLibrary,
  } = useDrawMaterials({
    form,
    formRef,
    setForm,
    dirtyFormKeysRef,
    drawMode,
    hasSceneImages,
    vectorRasterFallback,
    applyRecommendationLayer,
    clearRecommendationLayer,
    layersActive: layersPanelOpen || hasAssignedLayers || aiGenerateOpen,
    hasAssignedLayers,
    layersCounts: layersMembership.counts,
    engraveLayerStyle,
    connectionStatus,
  });
  const layerAssignButtons = resolveLayerAssignmentButtons(canvasElements, selectedIdsList, layersState, {
    surfaceOnlyMaterial: isSurfaceOnlyLibMat,
  });

  const {
    handleImportSceneFile,
    handleImportSvgFile,
    buildImportedVectorElement,
    clearReferenceElements,
    exportScene,
    downloadPng,
    downloadScene,
    downloadFromUrl,
  } = useDrawBoardIO({
    excalidrawAPI,
    excalidrawApiRef,
    sceneDirtyRef,
    drawMode,
    imageMode: form.image_mode,
    setSceneRev,
    setHasSceneImages,
    setStatus,
    maxWidthMm,
    layersState,
    onImportLayers: (importedLayers, importedElements) => {
      const nextLayers = pruneDeletedLayerElements(
        normalizeDrawLayersState(importedLayers),
        importedElements || [],
      );
      layersStateRef.current = nextLayers;
      setLayersState(nextLayers);
      setCanvasElements(importedElements || []);
    },
  });

  useEffect(() => {
    excalidrawApiRef.current = excalidrawAPI;
  }, [excalidrawAPI]);

  const effectiveVectorStyle = effectiveDrawVectorStyle(form.vector_style, {
    hasSceneImages,
    surfaceOnly: isSurfaceOnlyLibMat,
  });

  const {
    busy,
    setBusy,
    workflowId,
    setWorkflowId,
    workflowIdRef,
    result,
    setResult,
    previewSnap,
    setPreviewSnap,
    previewStale,
    previewStaleRef,
    previewActionSeqRef,
    buildDrawFormSig,
    web,
    jobSummary,
    generatePreview,
    inputKey,
    previewNote,
    previewDetail,
    previewError,
  } = useDrawPreview({
    form,
    drawMode,
    engraveRoute,
    effectiveVectorStyle,
    vectorRasterFallback,
    engraveLayerStyle,
    customParams,
    customPower,
    customFeed,
    customPasses,
    selectedOnly,
    selectionKey,
    sceneRev,
    canvasElements,
    layersState,
    layersStateRef,
    layersMembership,
    hasAssignedLayers,
    layerRecs,
    airCapability,
    fillSettings,
    materialApplied,
    motionPayload,
    maxWidthMm,
    maxHeightMm,
    hasRec,
    recPowerPct,
    recFeedMpm,
    recPasses,
    recPixelSizeMm,
    recParamSource,
    materialLibrary,
    excalidrawAPI,
    exportScene,
    setStatus,
    setFramingNote: setFramingNoteProxy,
    setJobStatusUnknown: setJobStatusUnknownProxy,
    setConfirmOpen: setConfirmOpenProxy,
    setRepeatSend: setRepeatSendProxy,
  });

  const canActOnWorkflow = Boolean(workflowId);
  const hostReady = drawTargetReady(form);
  const nextActions = Array.isArray(result?.result?.next_actions) ? result.result.next_actions : [];
  const summaryAllowsSend = summaryAllowsConfirmSend(jobSummary, nextActions);

  const {
    inFlightJobsRef,
    jobStatusUnknown,
    setJobStatusUnknown,
    confirmOpen,
    setConfirmOpen,
    repeatSend,
    setRepeatSend,
    indeterminateWorkflowIds,
    blockIfDrawDeviceUnavailable,
    openSendConfirmation,
    confirmSend,
    resumeWorkflow,
    cancelWorkflow,
  } = useDrawJob({
    active,
    form,
    formRef,
    connectionStatus,
    connectionStatusRef,
    activeJobs,
    dryRunStatus,
    workflowId,
    workflowIdRef,
    result,
    setResult,
    previewStale,
    previewStaleRef,
    hostReady,
    summaryAllowsSend,
    setBusy,
    setStatus,
    setFramingNote: setFramingNoteProxy,
    syncDrawStateToBackendRef,
    localSessionAcceptedRef,
  });

  const {
    framingBusy,
    framingNote,
    setFramingNote,
    runFraming,
  } = useDrawFraming({
    form,
    formRef,
    busy,
    setBusy,
    workflowId,
    workflowIdRef,
    result,
    previewStale,
    previewStaleRef,
    hostReady,
    framingShape,
    blockIfDrawDeviceUnavailable,
    setStatus,
  });

  previewSinkRef.current.setFramingNote = setFramingNote;
  previewSinkRef.current.setJobStatusUnknown = setJobStatusUnknown;
  previewSinkRef.current.setConfirmOpen = setConfirmOpen;
  previewSinkRef.current.setRepeatSend = setRepeatSend;

  const drawJobUnknown = Boolean((jobStatusUnknown && workflowId) || result?.result?.status === "unknown"
    || activeJobs.some((job) => workflowId && (job.workflowId || job.workflow_id || job.jobId || job.job_id) === workflowId
      && (job.stateUnknown || job.state === "unknown")));
  const [panel, setPanel] = useState("");
  useEffect(() => {
    if (panel && excalidrawAPI?.getAppState()?.openSidebar) {
      excalidrawAPI.toggleSidebar({ name: "default", force: false });
    }
  }, [panel, excalidrawAPI]);
  useEffect(() => {
    if (!active) setPanel("");
    else if (drawJobUnknown) setPanel("send");
  }, [active, drawJobUnknown]);

  const {
    lastPreviewHydrated,
    syncDrawStateToBackend,
    persistLayersWithScene,
    handleExcalidrawChange,
  } = useDrawScenePersistence({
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
    applyHydratedMaterialForm,
  });
  syncDrawStateToBackendRef.current = syncDrawStateToBackend;
  // 底部选中浮条：加粗线条 / 去杂点 / 加切割外框 + 撤回本次修改（DA-05，设计文档 §2.3 / §1.6）
  const selectionAi = useDrawSelectionAiEdit({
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
    surfaceOnlyMaterial: isSurfaceOnlyLibMat,
  });
  // 顶栏「AI 生图」弹窗（DA-09，设计 §2.1 / §2.2 / §2.6）：结果按预设落对图层、按建议尺寸落画布，进撤销；
  // 弹窗开关状态声明在 useDrawMaterials 之前（它用开关决定是否按多图层查推荐，见上方）
  const placeAiResult = (aiResult) =>
    placeAiResultOnCanvas({
      result: aiResult,
      excalidrawAPI,
      layersStateRef,
      engraveRoute,
      isSurfaceOnlyLibMat,
      buildImportedVectorElement,
      selectionAi,
      setLayersPanelOpen,
      setHasSceneImages,
      setStatus,
    });
  // 常驻页面（r49）重新显示时让画布重新量一次尺寸
  useEffect(() => {
    if (active) excalidrawAPI?.refresh?.();
  }, [active, excalidrawAPI]);

  useEffect(() => {
    const stage = boardStageRef.current;
    if (!stage || !excalidrawAPI || typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(() => {
      excalidrawAPI.refresh?.();
    });
    observer.observe(stage);
    return () => observer.disconnect();
  }, [excalidrawAPI]);

  // r40：把当前填充或切割设置存进材料库条目（只改图层设置；扫描偏移与机器加速度不随材料保存）
  const saveFillToMaterial = () => {
    const isCutStyle = drawIsCut(drawMode, effectiveVectorStyle);
    return saveLayerOptionsToMaterial({
      withFill: !isCutStyle,
      withCut: isCutStyle,
      errorTitle: `${isCutStyle ? "切割" : "填充"}设置不对`,
      onSaved: (msg) => {
        setStatus(msg);
        bumpRecRefresh();
      },
    });
  };

  const localDrawJobActive = isDrawJobActive({ result, workflowId, jobStatusUnknown, activeJobs });
  useAutoDrawDraft({
    enabled: Boolean(active && excalidrawAPI && lastPreviewHydrated && !busy && !confirmOpen && !localDrawJobActive),
    needsDraft: sceneRev !== "empty" && (!workflowId || previewStale),
    inputKey,
    generatePreview,
  });
  const externalBusy = isExternalMachineBusy(connectionStatus, localDrawJobActive || framingBusy);
  const externalReason = externalBusy ? externalMachineBusyReason(connectionStatus) : "";
  const canConfirmSend = canActOnWorkflow && !previewStale && hostReady && summaryAllowsSend && !externalBusy && !localDrawJobActive;

  // 顶栏常驻急停（2026-11-05）：只走 `/api/safe-action` 实时 0x18，绝不退化为 workflow cancel。
  // 顶栏已先停后端登记的任务；轮到本页说明任务已不在登记表（如刚全量发送完、GRBL 仍在执行缓冲）
  // 或任务通道挂起：只发给正在刻的设备和按下那一刻连着的设备，绝不按表单里填的地址发。
  // 隐藏画板只补发给尚在提交或跟踪中的原设备，当前页面仍可同时处理自己的设备。
  usePageEmergencyStop(
    ({ connectedTarget = connectedEstopTarget(connectionStatus) }) =>
      drawEstopContexts({ active, connectedTarget, inFlight: inFlightJobsRef.current.values() }),
    (outcome, run, contexts) => {
      const message = outcome.kind === "sent"
        ? `${outcome.message || "急停 0x18 已发送"}。软件急停不代表物理停机，请到设备旁确认；必要时按实体急停。`
        : `${outcome.message || "急停发送失败"}。请立即使用实体急停，并检查设备连接。`;
      setStatus(message);
      void showEstopResult(message, { run, title: outcome.kind === "sent" ? "已发送急停" : "急停未确认", tone: outcome.kind === "sent" ? "warning" : "error", target: estopResultTargets(contexts) });
    },
  );

  const {
    adoptRegistered,
    adoptFeedbackWorkflow,
  } = useDrawAdoption({
    workflowId,
    result,
    previewSnap,
    previewStale,
    hasAssignedLayers,
    previewActionSeqRef,
    buildDrawFormSig,
    setJobStatusUnknown,
    setWorkflowId,
    setResult,
    setPreviewSnap,
    setConfirmOpen,
    setRepeatSend,
    setCustomParams,
    setCustomPower,
    setCustomFeed,
    setCustomPasses,
    setStatus,
  });

  const hasReferenceBackdrop = canvasElements.some((el) => !el?.isDeleted && isDrawReferenceElement(el));
  const dockConn = connectionSummaryView(form, connectionStatus);
  const activeLayerCount = ["image", "engrave", "cut"].filter(
    (kind) => (layersMembership?.counts?.[kind] || 0) > 0,
  ).length;
  const empty = sceneRev === "empty";
  const method = hasAssignedLayers ? `${activeLayerCount} 层`
    : drawMode === "raster" || vectorRasterFallback ? "图片雕刻"
    : drawMode === "outline" ? "描轮廓"
    : ({ outline: "只描边", fill: "涂满", cut: "切下来" })[effectiveVectorStyle];
  const hasWhite = canvasElements.some((el) => !el.isDeleted && !isDrawReferenceElement(el)
    && [el.strokeColor, el.backgroundColor].some((value) => /^(?:white|#fff|#(?:f[6-9a-f]){3})$/i.test(value)));
  const selectedLayerKind = (() => {
    if (!selectedIdsList.length) return "";
    const byId = new Map(canvasElements.map((el) => [el?.id, el]));
    const kinds = new Set();
    for (const id of selectedIdsList) {
      const el = byId.get(id);
      const effectiveId = el?.type === "text" && el?.containerId ? el.containerId : id;
      const hit = ["image", "engrave", "cut"].find((kind) =>
        (layersState?.[kind]?.elementIds || []).includes(effectiveId),
      );
      if (!hit) return "";
      kinds.add(hit);
    }
    return kinds.size === 1 ? [...kinds][0] : "";
  })();

  const handleAssignLayer = (targetKind) => {
    const liveEls = excalidrawAPI?.getSceneElements?.() || canvasElements;
    const liveSelected = selectedElementIds(excalidrawAPI?.getAppState?.());
    const outcome = assignElementsToDrawLayer(
      layersStateRef.current,
      liveEls,
      liveSelected,
      targetKind,
      { surfaceOnlyMaterial: isSurfaceOnlyLibMat },
    );
    if (outcome.error) {
      setStatus(outcome.error);
      return;
    }
    setCanvasElements(liveEls);
    persistLayersWithScene(outcome.state);
    setLayersPanelOpen(true);
    const labelMap = { image: "图片雕刻", engrave: "线条雕刻", cut: "切割" };
    setStatus(`已将 ${outcome.assignedCount} 个图形放进「${labelMap[targetKind] || targetKind}」`);
  };
  const handleUnassignSelected = () => {
    const liveEls = excalidrawAPI?.getSceneElements?.() || canvasElements;
    const liveSelected = selectedElementIds(excalidrawAPI?.getAppState?.());
    const nextLayers = removeElementsFromDrawLayers(layersStateRef.current, liveSelected, liveEls);
    persistLayersWithScene(nextLayers);
    setStatus("已把选中的图形移出图层");
  };
  const handleClearSelection = () => {
    // 交给 Excalidraw updateScene 异步落定并经 onChange 刷新 selectionKey，
    // 避免同步抢先清空 selectionKey 时 useDrawSelectionAiEdit 读到旧 appState.selectedElementIds 后被去重卡死。
    excalidrawApiRef.current?.updateScene?.({
      appState: {
        selectedElementIds: {},
        selectedGroupIds: {},
        editingGroupId: null,
      },
    });
  };

  return (
    <div className="m-ui m-draw">
      <div hidden>
        <input
          ref={importInputRef}
          id="draw-import-scene-input"
          type="file"
          accept=".json,.excalidraw,application/json"
          className="sr-only-file"
          onChange={handleImportSceneFile}
          aria-label="导入场景文件"
        />
        <input
          ref={importSvgInputRef}
          id="draw-import-svg-input"
          type="file"
          accept=".svg,.dxf,image/svg+xml,image/vnd.dxf,application/dxf"
          className="sr-only-file"
          onChange={handleImportSvgFile}
          aria-label="导入 SVG / DXF 文件"
        />
      </div>

      <section className="m-draw-stage" ref={boardStageRef} data-testid="draw-stage">
        <div className="m-draw-board" style={{ backgroundImage: `url(${materialLook(form.material).texture})` }} />
        <DrawBoardCanvas setExcalidrawAPI={setExcalidrawAPI} initialScene={initialScene} onChange={handleExcalidrawChange} />
        <DrawTools api={excalidrawAPI} stage={boardStageRef} open={setPanel} empty={empty && !hasReferenceBackdrop}
          onAi={() => setAiGenerateOpen(true)} warning={panel ? "" : drawSyncWarning} undoClear={canUndoClear ? undoClearCanvas : null}
          status={status} statusSticky={statusSticky} onDismissStatus={() => setStatus("")}
          alert={drawJobUnknown ? <button role="alert" onClick={() => setPanel("send")}>状态未知，请到设备旁确认</button>
            : !empty && previewError ? <button role="alert" onClick={() => setPanel("send")}>{previewError}</button>
            : hasReferenceBackdrop ? <button id="draw-clear-reference-chip" onClick={clearReferenceElements}>移除底图</button>
            : hasWhite ? <span id="draw-white-note">白色不刻，涂满时盖住的部分留白</span> : null}>
          <DrawSelectionAiBar selection={selectionAi.selection} working={selectionAi.working}
            canUndo={selectionAi.canUndo} undoLabel={selectionAi.undoLabel} onAction={selectionAi.runAction}
            onInstruction={selectionAi.runInstruction} onCancel={selectionAi.cancelActive} onUndo={selectionAi.undoLast}
            layerAssignButtons={layerAssignButtons} selectedLayerKind={selectedLayerKind}
            onAssignLayer={handleAssignLayer} onUnassignSelected={handleUnassignSelected}
            onClearSelection={handleClearSelection} onStyle={() => setPanel("style")} active={active} />
        </DrawTools>
      </section>
      <DrawBar {...{
        form, empty, method, busy, workflowId, previewStale, previewError, result, jobSummary,
        hostReady, canConfirmSend, externalBusy, externalReason, openSendConfirmation, runFraming,
        onOpenConnection, generatePreview,
      }} open={setPanel} onAi={() => setAiGenerateOpen(true)} jobActive={localDrawJobActive} />
      <DrawPanels panel={panel} open={setPanel} drawSyncWarning={drawSyncWarning} onOpenTwin={onOpenTwin} onOpenTwinHistory={onOpenTwinHistory}
          status={status} previewError={previewError}
          files={{ importInputRef, importSvgInputRef, downloadScene, downloadPng, hasReferenceBackdrop,
            clearReferenceElements, canUndoClear, undoClearCanvas, clearCanvas }}
          materialCardProps={{
            form,
            updateForm,
            drawMode,
            engraveRoute,
            setEngraveRoute,
            engraveRouteSaving,
            engraveRouteReadOnly,
            applyImageQualityPreset: (key) => {
              const next = applyImagePreset(key);
              if (!next) return;
              dirtyFormKeysRef.current.add("image_mode");
              dirtyFormKeysRef.current.add("line_interval_scale");
              setForm((current) => ({ ...current, image_mode: next.imageMode, line_interval_scale: next.intervalScale }));
            },
            materialLibrary,
            materialMode,
            materialSelectValue,
            handleMaterialSelectChange,
            handleThicknessSelectChange,
            handleReturnToLibrary,
            materialRefreshBusy,
            refreshMaterialLibrary,
            selectedOnly,
            setSelectedOnly,
            selectionKey,
            hasSceneImages,
            fillSettings,
            updateFillSettings,
            materialApplied,
            materialLayer,
            saveFillToMaterial,
            hasRec,
            recPowerPct,
            recFeedMpm,
            recPasses,
            recParamSource,
            customParams,
            setCustomParams,
            customPower,
            setCustomPower,
            customFeed,
            setCustomFeed,
            customPasses,
            setCustomPasses,
            maxWidthMm,
            maxHeightMm,
            workspaceLimits: effectiveWorkspaceLimits,
            previewDetail,
            onResetManualLimits: canEditProfiles ? handleResetManualLimits : null,
            layersPanelOpen,
            onToggleLayersPanel: setLayersPanelOpen,
            layersState,
            layersMembership,
            layerAssignButtons,
            layerRecs,
            airCapability,
            onAssignLayer: handleAssignLayer,
            onUnassignSelected: handleUnassignSelected,
            onClearLayer: (kind) => {
              const nextLayers = clearDrawLayerElements(layersStateRef.current, kind);
              persistLayersWithScene(nextLayers);
              const labelMap = { image: "图片雕刻", engrave: "线条雕刻", cut: "切割" };
              setStatus(`已清空「${labelMap[kind] || kind}」图层`);
            },
            onUpdateLayerParam: (kind, patch) => {
              const prev = layersStateRef.current;
              const nextLayers = {
                ...prev,
                [kind]: {
                  ...prev[kind],
                  ...patch,
                },
              };
              persistLayersWithScene(nextLayers);
            },
            onResetLayerParams: (kind) => {
              const nextLayers = resetDrawLayerParams(layersStateRef.current, kind);
              persistLayersWithScene(nextLayers);
              const labelMap = { image: "图片雕刻", engrave: "线条雕刻", cut: "切割" };
              setStatus(`已恢复「${labelMap[kind] || kind}」图层推荐参数`);
            },
          }}
          sendCardProps={{
            connectionView: dockConn,
            onOpenConnection,
            form,
            busy,
            framingBusy,
            excalidrawAPI,
            workflowId,
            result,
            web,
            jobSummary,
            previewStale,
            hostReady,
            canActOnWorkflow,
            canConfirmSend,
            summaryAllowsSend,
            framingShape,
            setFramingShape: handleFramingShapeChange,
            framingShapeReadOnly: !canEditProfiles,
            motionPayload,
            workArea: { width_mm: maxWidthMm, height_mm: maxHeightMm },
            setStatus,
            generatePreview,
            openSendConfirmation,
            resumeWorkflow,
            runFraming,
            cancelWorkflow,
            adoptRegistered,
            adoptFeedbackWorkflow,
            downloadFromUrl,
            jobStatusUnknown,
            activeJobs,
            framingNote: canActOnWorkflow && !previewStale ? framingNote : "",
            previewNote,
            connectionStatus,
            dryRunEnabled: dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined,
          }}
      />

      <AiGenerateModal
        open={aiGenerateOpen}
        active={active}
        onClose={() => {
          setAiGenerateOpen(false);
          onAiSlotJumpHandled?.();
        }}
        workArea={{ width_mm: maxWidthMm, height_mm: maxHeightMm }}
        rasterPxPerMm={effectiveDrawAiRasterPxPerMm({
          pixelSizeMm: (layersPanelOpen || hasAssignedLayers || aiGenerateOpen)
            ? (layerRecs?.image?.pixelSizeMm ?? recPixelSizeMm)
            : recPixelSizeMm,
          lineIntervalScale: form.line_interval_scale,
        })}
        initialConfigSlot={aiSlotJump?.slotId || ""}
        configSlotNonce={aiSlotJump?.nonce || 0}
        onPlace={placeAiResult}
      />

      {confirmOpen && (
        <SendConfirmDialog
          workflow={result?.result}
          summary={jobSummary}
          material={form.material}
          thickness={form.thickness_mm}
          fallbackOrigin={form.origin}
          target={hostReady ? drawTargetLabel(form) : ""}
          sdAvailable={!isSerial(form) && Boolean(connectionStatus?.isFluidnc)}
          busy={busy}
          sendAllowed={canConfirmSend}
          onCancel={() => {
            setConfirmOpen(false);
            setRepeatSend((current) => setMovedMaterialAcknowledged(current, false));
          }}
          onConfirm={confirmSend}
          dryRunStatus={dryRunStatus}
          requireMovedAck={requiresMovedMaterialAcknowledgement(repeatSend) || indeterminateWorkflowIds.has(workflowId)}
          startUncertain={indeterminateWorkflowIds.has(workflowId)}
          movedAcknowledged={Boolean(repeatSend.movedMaterialAcknowledged)}
          onMovedAckChange={(value) =>
            setRepeatSend((current) => setMovedMaterialAcknowledged(current, value))
          }
          safetyWarning={resolveSoftLimitSendWarning(form, undefined, connectionStatus)}
          sendWarnings={result?.result?.send_result?.warnings}
        />
      )}
    </div>
  );
}
