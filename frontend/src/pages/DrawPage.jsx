import React, { useCallback, useEffect, useRef, useState } from "react";
import "@excalidraw/excalidraw/index.css";
import {
  Route,
  SlidersHorizontal,
} from "lucide-react";
import {
  DRAW_SCENE_KEY,
  parseDrawScene,
  readStored,
} from "../drawScenePersist.js";
import { extractUploadedAirAssistNotice, summaryAllowsConfirmSend } from "../jobSummaryView.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import {
  requiresMovedMaterialAcknowledgement,
  setMovedMaterialAcknowledged,
} from "../repeatSendGuard.js";
import { showEstopResult } from "../appDialog.js";
import { drawEstopContexts, estopTargetArgs } from "../globalEstop.js";
import { usePageEmergencyStop } from "../usePageEstop.js";
import { applyImagePreset } from "../qualityPresets.js";
import {
  MACHINE_FEATURES_EVENT,
  connectionSummaryView,
  resolveAirAssistCapability,
  resolveSoftLimitSendWarning,
} from "../deviceConnection.js";
import { useLaserMachineCalibration } from "../useLaserMachineCalibration.js";
import { drawOriginNote } from "../registrationState.js";
import { isDrawReferenceElement } from "../drawReference.js";
import { isDrawJobActive } from "../components/draw/DrawSendCard.jsx";
import { DrawBoardCanvas } from "../components/draw/DrawBoardCanvas.jsx";
import { DrawFloatingToolbar } from "../components/draw/DrawFloatingToolbar.jsx";
import { DrawBottomDock } from "../components/draw/DrawBottomDock.jsx";
import { DrawDrawerEntries } from "../components/draw/DrawDrawerEntries.jsx";
import { DrawDrawer } from "../components/draw/DrawDrawer.jsx";
import { SendConfirmDialog } from "../components/draw/SendConfirmDialog.jsx";
import { useDrawBoardIO } from "../components/draw/useDrawBoardIO.js";
import { useDrawDrawer } from "../components/draw/useDrawDrawer.js";
import { useDrawMaterials } from "../components/draw/useDrawMaterials.js";
import { useDrawScenePersistence } from "../components/draw/useDrawScenePersistence.js";
import { AiGenerateModal } from "../components/draw/AiGenerateModal.jsx";
import { effectiveDrawAiRasterPxPerMm } from "../drawAiGenerate.js";
import { useDrawSelectionAiEdit } from "../components/draw/useDrawSelectionAiEdit.js";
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
  onNavigate,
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
  const [status, setStatus] = useState("准备就绪");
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

  const drawJobUnknown = Boolean((jobStatusUnknown && workflowId) || result?.result?.status === "unknown");
  const {
    drawerOpen,
    drawerTab,
    drawerPinned,
    drawerRef,
    openDrawer,
    setDrawerTab,
    closeDrawer,
    toggleDrawer,
    toggleDrawerPinned,
    handleExcalidrawOverlayChange,
  } = useDrawDrawer({
    active,
    drawJobUnknown,
    excalidrawApiRef,
  });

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
    onExcalidrawOverlayChange: handleExcalidrawOverlayChange,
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
  const canConfirmSend = canActOnWorkflow && !previewStale && hostReady && summaryAllowsSend && !externalBusy;

  // 顶栏常驻急停（2026-11-05）：只走 `/api/safe-action` 实时 0x18，绝不退化为 workflow cancel。
  // 顶栏已先停后端登记的任务；轮到本页说明任务已不在登记表（如刚全量发送完、GRBL 仍在执行缓冲）
  // 或任务通道挂起，此时按任务编号失败后改用本页设备目标新开连接写 0x18（`usePageEmergencyStop`）。
  // 隐藏画板只补发给尚在提交或跟踪中的原设备，当前页面仍可同时处理自己的设备。
  usePageEmergencyStop(
    () => drawEstopContexts({ active, target: estopTargetArgs(form), connectionStatus, inFlight: inFlightJobsRef.current.values() }),
    (outcome, run) => {
      const message = outcome.kind === "sent"
        ? `${outcome.message || "急停 0x18 已发送"}。软件急停不代表物理停机，请到设备旁确认；必要时按实体急停。`
        : `${outcome.message || "急停发送失败"}。请立即使用实体急停，并检查设备连接。`;
      setStatus(message);
      void showEstopResult(message, { run, title: outcome.kind === "sent" ? "已发送急停" : "急停未确认", tone: outcome.kind === "sent" ? "warning" : "error" });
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
  const dockMaterialText = `${form.material || "未选材料"} · ${
    form.thickness_mm === "surface" ? "表面通用" : `${form.thickness_mm || "-"}mm`
  }${activeLayerCount > 0 ? ` · ${activeLayerCount} 层` : ""}`;
  const dockNeedsConn = canActOnWorkflow && !previewStale && summaryAllowsSend && !hostReady;
  const dockPreviewSize = (() => {
    const w = Number(jobSummary?.actual_width_mm ?? result?.result?.artifacts?.width_mm);
    const h = Number(jobSummary?.actual_height_mm ?? result?.result?.artifacts?.height_mm);
    return Number.isFinite(w) && w > 0 && Number.isFinite(h) && h > 0 ? `${w.toFixed(0)}×${h.toFixed(0)}mm` : "";
  })();
  const dockPreviewSeconds = Number(jobSummary?.estimated_seconds ?? result?.result?.artifacts?.time_estimate?.estimated_seconds);
  const dockSummaryText = previewStale
    ? "预览已过期 · 重算"
    : [
        dockPreviewSize,
        Number.isFinite(dockPreviewSeconds) && dockPreviewSeconds > 0 ? `约 ${Math.round(dockPreviewSeconds)}s` : "",
      ].filter(Boolean).join(" · ") || "查看刀路";
  const drawJobActive = isDrawJobActive({ result, workflowId, jobStatusUnknown, activeJobs });
  const hasSelection = Boolean(selectionAi.selection?.mode && selectionAi.selection.mode !== "none");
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
    const labelMap = { image: "图片雕刻", engrave: "矢量雕刻", cut: "切割" };
    setStatus(`已将 ${outcome.assignedCount} 个元素放入「${labelMap[targetKind] || targetKind}」图层`);
  };
  const handleUnassignSelected = () => {
    const liveEls = excalidrawAPI?.getSceneElements?.() || canvasElements;
    const liveSelected = selectedElementIds(excalidrawAPI?.getAppState?.());
    const nextLayers = removeElementsFromDrawLayers(layersStateRef.current, liveSelected, liveEls);
    persistLayersWithScene(nextLayers);
    setStatus("已将选中元素移出图层");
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

  const renderDrawTopRightUI = () => (
    <div className="draw-top-right-tabs" role="toolbar" aria-label="画板右侧抽屉入口">
      <button
        type="button"
        id="draw-tab-craft-btn"
        className={`draw-top-tab${drawerOpen && drawerTab === "craft" ? " is-open" : ""}`}
        aria-expanded={drawerOpen && drawerTab === "craft"}
        onClick={() => toggleDrawer("craft")}
        title="打开或收起「工艺与图层」抽屉"
      >
        <SlidersHorizontal size={13} aria-hidden="true" />
        <span>工艺与图层</span>
        {activeLayerCount > 0 ? <span className="draw-top-tab-count mono">{activeLayerCount}</span> : null}
      </button>
      <button
        type="button"
        id="draw-tab-send-btn"
        className={`draw-top-tab${drawerOpen && drawerTab === "send" ? " is-open" : ""}`}
        aria-expanded={drawerOpen && drawerTab === "send"}
        onClick={() => toggleDrawer("send")}
        title="打开或收起「刀路与发送」抽屉"
      >
        {drawJobUnknown ? (
          <span className="draw-top-tab-dot is-warn" aria-hidden="true" />
        ) : drawJobActive ? (
          <span className="draw-top-tab-dot is-running" aria-hidden="true" />
        ) : previewStale ? (
          <span className="draw-top-tab-dot is-warn" aria-hidden="true" />
        ) : canActOnWorkflow ? (
          <span className="draw-top-tab-dot is-ok" aria-hidden="true" />
        ) : null}
        <Route size={13} aria-hidden="true" />
        <span>刀路与发送</span>
      </button>
    </div>
  );

  return (
    <div className="app-shell ob-page ob-draw-page">
      {/* 隐藏文件选择输入常驻挂载，保证菜单收起时也能直接唤起或被触发 */}
      <div className="draw-file-inputs">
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

      {/* 全屏纯画布 + 右侧按需滑出（可固定并排）双抽屉（2026-12-14 用户确认 v4 极简沉浸方案） */}
      <section className={`workspace ob-draw ob-draw-stage-shell${drawerPinned && drawerOpen ? " is-drawer-pinned" : ""}`}>
        <div className="canvas-panel ob-board ob-board-stage" ref={boardStageRef}>
          <DrawBoardCanvas
            setExcalidrawAPI={setExcalidrawAPI}
            excalidrawAPI={excalidrawAPI}
            busy={busy}
            initialScene={initialScene}
            renderTopRightUI={renderDrawTopRightUI}
            onChange={handleExcalidrawChange}
            importInputRef={importInputRef}
            importSvgInputRef={importSvgInputRef}
            downloadScene={downloadScene}
            downloadPng={downloadPng}
            hasReferenceBackdrop={hasReferenceBackdrop}
            clearReferenceElements={clearReferenceElements}
            canUndoClear={canUndoClear}
            undoClearCanvas={undoClearCanvas}
            clearCanvas={clearCanvas}
          />

          <DrawFloatingToolbar
            busy={busy}
            excalidrawAPI={excalidrawAPI}
            onOpenAiGenerate={() => setAiGenerateOpen(true)}
            canUndoClear={canUndoClear}
            undoClearCanvas={undoClearCanvas}
            hasReferenceBackdrop={hasReferenceBackdrop}
            clearReferenceElements={clearReferenceElements}
            status={status}
            drawSyncWarning={drawSyncWarning}
          />

          <DrawBottomDock
            drawerEntries={
              <DrawDrawerEntries
                onOpen={openDrawer}
                materialText={dockMaterialText}
                sendText={canActOnWorkflow ? dockSummaryText : ""}
              />
            }
            hasSelection={hasSelection}
            selectionAi={selectionAi}
            layerAssignButtons={layerAssignButtons}
            selectedLayerKind={selectedLayerKind}
            handleAssignLayer={handleAssignLayer}
            handleUnassignSelected={handleUnassignSelected}
            handleClearSelection={handleClearSelection}
            generatePreview={generatePreview}
            busy={busy}
            excalidrawAPI={excalidrawAPI}
            workflowId={workflowId}
            openDrawer={openDrawer}
            dockMaterialText={dockMaterialText}
            onOpenConnection={onOpenConnection}
            dockConn={dockConn}
            result={result}
            canActOnWorkflow={canActOnWorkflow}
            previewStale={previewStale}
            dockSummaryText={dockSummaryText}
            jobSummary={jobSummary}
            hostReady={hostReady}
            runFraming={runFraming}
            externalBusy={externalBusy}
            externalReason={externalReason}
            form={form}
            dockNeedsConn={dockNeedsConn}
            openSendConfirmation={openSendConfirmation}
            canConfirmSend={canConfirmSend}
            summaryAllowsSend={summaryAllowsSend}
            sendDrawerOpen={drawerOpen && drawerTab === "send"}
          />
        </div>

        <DrawDrawer
          drawerRef={drawerRef}
          drawerOpen={drawerOpen}
          drawerPinned={drawerPinned}
          drawerTab={drawerTab}
          setDrawerTab={setDrawerTab}
          toggleDrawerPinned={toggleDrawerPinned}
          closeDrawer={closeDrawer}
          drawSyncWarning={drawSyncWarning}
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
              const labelMap = { image: "图片雕刻", engrave: "矢量雕刻", cut: "切割" };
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
              const labelMap = { image: "图片雕刻", engrave: "矢量雕刻", cut: "切割" };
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
            connectionStatus,
            dryRunEnabled: dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined,
          }}
        />
      </section>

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
          summary={jobSummary}
          originNote={drawOriginNote(result?.result)}
          target={hostReady ? drawTargetLabel(form) : ""}
          sdAvailable={!isSerial(form) && Boolean(connectionStatus?.isFluidnc)}
          busy={busy}
          sendAllowed={summaryAllowsSend}
          onCancel={() => setConfirmOpen(false)}
          onConfirm={confirmSend}
          dryRunStatus={dryRunStatus}
          requireMovedAck={requiresMovedMaterialAcknowledgement(repeatSend) || indeterminateWorkflowIds.has(workflowId)}
          movedAcknowledged={Boolean(repeatSend.movedMaterialAcknowledged)}
          onMovedAckChange={(value) =>
            setRepeatSend((current) => setMovedMaterialAcknowledged(current, value))
          }
          safetyWarning={resolveSoftLimitSendWarning(form, undefined, connectionStatus)}
          sendWarnings={result?.result?.send_result?.warnings}
          airAssistNotice={extractUploadedAirAssistNotice(result?.result)}
        />
      )}
    </div>
  );
}
