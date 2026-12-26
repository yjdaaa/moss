import React, { useEffect, useRef, useState } from "react";
import { convertToExcalidrawElements, newElementWith } from "@excalidraw/excalidraw";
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
  LAST_ACCEPTED_FINGERPRINT_KEY,
  applyConfirmSendResponse,
  applyPreviewFingerprintSuccess,
  canSubmitConfirmSend,
  createRepeatSendState,
  isNestedSenderAccepted,
  requiresMovedMaterialAcknowledgement,
  setMovedMaterialAcknowledged,
} from "../repeatSendGuard.js";
import { postJson, uploadRawFile } from "../api/client.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../approvalState.js";
import {
  buildConfirmSendPayload,
  connectedChannelMismatchReason,
  dryRunChangedDuringConfirmReason,
  extractConfirmSendWarnings,
  isDryRunEnabled,
  parseConfirmSendError,
} from "../confirmSend.js";
import { showAlert, showConfirm, showEstopResult } from "../appDialog.js";
import { drawEstopContexts, estopTargetArgs, estopTargetFromDescription } from "../globalEstop.js";
import { settleInFlight, trackInFlight } from "../app/inFlightTargets.js";
import { usePageEmergencyStop } from "../usePageEstop.js";
import {
  applyJobPoll,
  createLaunchId,
  jobSafetyNotice,
  launchIndeterminateMessage,
  launchNotStartedMessage,
  pollLaunchStatusAndVoid,
  startJobPolling,
} from "../approvalJobMonitor.js";
import { TERMINAL_STATUSES } from "../state/statusNormalize.js";
import { manualParamsPayload, runExclusive, workbenchResumeSendPrompt } from "../workbenchParams.js";
import { canResumeJob, getResumeStartLine, sendProgressFromResult } from "../estopResumeState.js";
import { applyImagePreset } from "../qualityPresets.js";
import { useEngraveRoute } from "../useEngraveRoute.js";
import {
  MACHINE_FEATURES_EVENT,
  connectionSummaryView,
  connectionTargetKey,
  resolveAirAssistCapability,
  resolveSoftLimitSendWarning,
} from "../deviceConnection.js";
import { useDeviceConnection } from "../useDeviceConnection.js";
import { useLaserMachineCalibration } from "../useLaserMachineCalibration.js";
import {
  adoptRegisteredDrawRecord,
  drawFramingExtent,
  drawOriginNote,
} from "../registrationState.js";
import { framingOutline } from "../aiPreviewState.js";
import {
  TIME_CALIBRATION_CHANGED_EVENT,
  fillResultNote,
  fillSettingsPayload,
  fillSettingsSignature,
  rasterScanPayload,
  rasterScanSignature,
  stripTimeCalibrationFromDrawResult,
  stripTimeCalibrationFromStatus,
  timeEstimateNote,
} from "../fillOptions.js";
import { isDrawReferenceElement } from "../drawReference.js";
import { isDrawJobActive } from "../components/draw/DrawSendCard.jsx";
import { DrawBoardCanvas } from "../components/draw/DrawBoardCanvas.jsx";
import { DrawFloatingToolbar } from "../components/draw/DrawFloatingToolbar.jsx";
import { DrawBottomDock } from "../components/draw/DrawBottomDock.jsx";
import { DrawDrawerEntries } from "../components/draw/DrawDrawerEntries.jsx";
import { DrawDrawer } from "../components/draw/DrawDrawer.jsx";
import { SendConfirmDialog } from "../components/draw/SendConfirmDialog.jsx";
import { blobToDataUrl, useDrawBoardIO } from "../components/draw/useDrawBoardIO.js";
import { useDrawDrawer } from "../components/draw/useDrawDrawer.js";
import { useDrawMaterials } from "../components/draw/useDrawMaterials.js";
import { useDrawScenePersistence } from "../components/draw/useDrawScenePersistence.js";
import { AiGenerateModal } from "../components/draw/AiGenerateModal.jsx";
import {
  canvasSizeFromMm,
  DRAW_AI_LAYER_LABELS,
  drawAiBitmapSizeMm,
  drawAiPlacementOrigin,
  drawAiPreset,
  effectiveDrawAiRasterPxPerMm,
  planDrawAiLayerAssignment,
} from "../drawAiGenerate.js";
import { assignUnlayeredToDefaultLayers } from "../drawAiEdit.js";
import { extractSvgVectors } from "../svgImport.js";
import { useDrawSelectionAiEdit } from "../components/draw/useDrawSelectionAiEdit.js";
import {
  assignElementsToDrawLayer,
  buildDrawPreviewRequest,
  clearDrawLayerElements,
  drawLayersFillSignature,
  drawLayersSignature,
  normalizeDrawLayersState,
  pruneDeletedLayerElements,
  removeElementsFromDrawLayers,
  resetDrawLayerParams,
  resolveDrawLayersMembership,
  resolveEngraveLayerVectorStyle,
  resolveLayerAssignmentButtons,
  resolveLayerRecommendation,
  validateLayerParams,
} from "../drawLayers.js";
import {
  buildDrawFramingPayload,
  checkDerivedDrawAdoption,
  drawFeedbackInputs,
  drawFramingOutlineError,
  selectedElementIds,
  computeSceneRevision,
  drawConnectionPayload,
  drawGenerationSignature,
  drawRasterImagePayload,
  drawIsCut,
  drawRequestMode,
  drawVectorLayerFlags,
  effectiveDrawVectorStyle,
  drawTargetLabel,
  drawTargetMissingText,
  drawTargetReady,
  formatFramingStatus,
  framingConfirmText,
  hasSceneImageElements,
  isDrawPreviewStale,
  isSerial,
  machineParamSignature,
  readDrawDefaultForm,
  safeBrowserStorage,
  validateDrawDimensions,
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
    connectionMode,
    setConnectionMode,
    serialPort,
    setSerialPort,
    baudrate,
    setBaudrate,
    networkHost,
    setNetworkHost,
    telnetPort,
    setTelnetPort,
  } = useDeviceConnection();
  // 挂载时惰性读取（存储被禁用时退回默认值，连接字段统一跟随全局 useDeviceConnection）
  const [form, setForm] = useState(() => ({
    ...readDrawDefaultForm(),
    connection_mode: connectionMode,
    port: serialPort,
    baudrate: String(baudrate),
    network_host: networkHost,
    network_telnet_port: String(telnetPort),
  }));
  useEffect(() => {
    setForm((current) => {
      const nextBaud = String(baudrate);
      const nextTelnet = String(telnetPort);
      if (
        current.connection_mode === connectionMode
        && current.port === serialPort
        && current.baudrate === nextBaud
        && current.network_host === networkHost
        && current.network_telnet_port === nextTelnet
      ) {
        return current;
      }
      return {
        ...current,
        connection_mode: connectionMode,
        port: serialPort,
        baudrate: nextBaud,
        network_host: networkHost,
        network_telnet_port: nextTelnet,
      };
    });
  }, [connectionMode, serialPort, baudrate, networkHost, telnetPort]);
  // 雕刻路线全局开关（2026-11-17 技术书 r45，与工作台、语音同一个值）：矢量 → vector；
  // 转图片 → 按“转图片方式”光栅扫描 raster / 轮廓描边 outline。请求照样写明实际 mode
  const {
    route: engraveRoute,
    setRoute: setEngraveRoute,
    saving: engraveRouteSaving,
    readOnly: engraveRouteReadOnly,
  } = useEngraveRoute();
  const drawMode = drawRequestMode(engraveRoute, form.image_strategy);
  const [busy, setBusy] = useState(false);
  const [framingBusy, setFramingBusy] = useState(false);
  const [status, setStatus] = useState("准备就绪");
  const [framingNote, setFramingNote] = useState("");
  const [drawSyncWarning, setDrawSyncWarning] = useState("");
  const [workflowId, setWorkflowId] = useState("");
  useEffect(() => {
    setFramingNote("");
  }, [workflowId]);
  const [result, setResult] = useState(null);
  const [jobStatusUnknown, setJobStatusUnknown] = useState(false);
  const [sceneRev, setSceneRev] = useState(() => computeSceneRevision(initialScene?.elements));
  // 一键清空画布后的“撤销清空”：清空前的图形，画了新东西后作废
  const clearedSceneRef = useRef(null);
  const [canUndoClear, setCanUndoClear] = useState(false);
  const [previewSnap, setPreviewSnap] = useState(null);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const dryRunStatusRef = useRef(dryRunStatus);
  dryRunStatusRef.current = dryRunStatus;
  const confirmDryRunRef = useRef(null);
  // 自定义功率 / 速度 / 遍数与「只刻选中图形」并入持久化 form（localStorage + /api/draw/state），重启恢复后预览不误报过期
  const customParams = form.custom_params === true || form.custom_params === "true";
  const customPower = String(form.custom_power ?? "40");
  const customFeed = String(form.custom_feed ?? "1500");
  const customPasses = String(form.custom_passes ?? "1");
  const setCustomParams = (next) => {
    dirtyFormKeysRef.current.add("custom_params");
    setForm((current) => {
      const prev = current.custom_params === true || current.custom_params === "true";
      const resolved = typeof next === "function" ? next(prev) : next;
      return { ...current, custom_params: resolved ? "true" : "false" };
    });
  };
  const setCustomPower = (next) => {
    dirtyFormKeysRef.current.add("custom_power");
    setForm((current) => ({
      ...current,
      custom_power: String(typeof next === "function" ? next(String(current.custom_power ?? "40")) : next),
    }));
  };
  const setCustomFeed = (next) => {
    dirtyFormKeysRef.current.add("custom_feed");
    setForm((current) => ({
      ...current,
      custom_feed: String(typeof next === "function" ? next(String(current.custom_feed ?? "1500")) : next),
    }));
  };
  const setCustomPasses = (next) => {
    dirtyFormKeysRef.current.add("custom_passes");
    setForm((current) => ({
      ...current,
      custom_passes: String(typeof next === "function" ? next(String(current.custom_passes ?? "1")) : next),
    }));
  };
  const [repeatSend, setRepeatSend] = useState(() => createRepeatSendState(safeBrowserStorage()));
  const [indeterminateWorkflowIds, setIndeterminateWorkflowIds] = useState(() => new Set());
  const indeterminateWorkflowIdsRef = useRef(indeterminateWorkflowIds);
  indeterminateWorkflowIdsRef.current = indeterminateWorkflowIds;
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
  // 只刻选中的图形（矢量模式）：选区变化计入预览签名，开关本身随表单持久化
  const selectedOnly = form.selected_only === true || form.selected_only === "true";
  const setSelectedOnly = (next) => {
    dirtyFormKeysRef.current.add("selected_only");
    setForm((current) => {
      const prev = current.selected_only === true || current.selected_only === "true";
      const resolved = typeof next === "function" ? next(prev) : next;
      return { ...current, selected_only: resolved ? "true" : "false" };
    });
  };
  const [selectionKey, setSelectionKey] = useState("");
  const [hasSceneImages, setHasSceneImages] = useState(() => hasSceneImageElements(initialScene?.elements));
  const [canvasElements, setCanvasElements] = useState(() => initialScene?.elements || []);
  const [layersState, setLayersState] = useState(() =>
    pruneDeletedLayerElements(normalizeDrawLayersState(initialScene?.layers), initialScene?.elements || []),
  );
  const layersStateRef = useRef(layersState);
  layersStateRef.current = layersState;
  const clearedLayersRef = useRef(null);
  const [featuresTick, setFeaturesTick] = useState(0);
  useEffect(() => {
    const onFeatures = () => setFeaturesTick((n) => n + 1);
    const onTimeCalibrationChanged = () => {
      setResult((prev) => stripTimeCalibrationFromDrawResult(prev));
      setStatus((prev) => stripTimeCalibrationFromStatus(prev));
    };
    window.addEventListener(MACHINE_FEATURES_EVENT, onFeatures);
    window.addEventListener(TIME_CALIBRATION_CHANGED_EVENT, onTimeCalibrationChanged);
    return () => {
      window.removeEventListener(MACHINE_FEATURES_EVENT, onFeatures);
      window.removeEventListener(TIME_CALIBRATION_CHANGED_EVENT, onTimeCalibrationChanged);
    };
  }, []);
  const layersMembership = resolveDrawLayersMembership(layersState, canvasElements);
  const hasAssignedLayers = layersMembership.hasAssignedLayers;
  const [layersPanelOpen, setLayersPanelOpen] = useState(() => hasAssignedLayers);
  const excalidrawApiRef = useRef(null);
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
  const formRef = useRef(form);
  formRef.current = form;
  const connectionStatusRef = useRef(connectionStatus);
  connectionStatusRef.current = connectionStatus;
  const resumeFlowRef = useRef(false);
  const framingFlowRef = useRef(false);
  const persistedRef = useRef({});
  const inFlightJobsRef = useRef(new Map());
  const workflowIdRef = useRef(workflowId);
  workflowIdRef.current = workflowId;
  const importInputRef = useRef(null);
  const importSvgInputRef = useRef(null);
  const boardStageRef = useRef(null);
  // 两点对位的原画板任务：当前任务本身，或（已换成对位结果时）它指回的原任务
  const registrationSourceRef = useRef("");
  // #23 / #24：保护挂载恢复期，不清空上次预览指针、不被旧响应覆写，并同步到后端应用数据目录
  const previewActionSeqRef = useRef(0);
  // busy 归哪次生成预览所有：对位 / 反馈调参采纳会递增 previewActionSeqRef 丢弃进行中预览的结果，但不能因此让 busy 永远不复位
  const previewBusySeqRef = useRef(0);
  const sceneDirtyRef = useRef(false);
  const dirtyFormKeysRef = useRef(new Set());
  const localSessionAcceptedRef = useRef(false);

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

  useEffect(() => {
    const jobs = inFlightJobsRef.current;
    return () => {
      for (const job of jobs.values()) job.stop?.();
      jobs.clear();
    };
  }, []);

  const {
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
  const placeAiResult = async (result) => {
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
      const ok = await showConfirm(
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
    if (convertedFromCut) notes.push("表面通用材料不支持切割，已按确认改为矢量雕刻");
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
    setTimeout(() => api.scrollToContent?.([element], { fitToContent: true }), 40);
    const text = [
      `已放到画布：${preset.label}（${Number(placedSize.width_mm).toFixed(0)}×${Number(placedSize.height_mm).toFixed(0)} mm）`,
      ...notes,
      "不满意可点「撤回本次修改」",
    ].join("；");
    setStatus(text);
    return text;
  };
  // 常驻页面（r49）重新显示时让画布重新量一次尺寸
  useEffect(() => {
    if (active) excalidrawAPI?.refresh?.();
  }, [active, excalidrawAPI]);

  // 离开画板期间机器、材料或原点都可能动过：发送确认作废，回来重新确认（已提交的发送不受影响）
  useEffect(() => {
    if (active) return;
    setConfirmOpen(false);
    setRepeatSend((current) => setMovedMaterialAcknowledged(current, false));
  }, [active]);

  useEffect(() => {
    const stage = boardStageRef.current;
    if (!stage || !excalidrawAPI || typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(() => {
      excalidrawAPI.refresh?.();
    });
    observer.observe(stage);
    return () => observer.disconnect();
  }, [excalidrawAPI]);

  useEffect(() => {
    formRef.current = form;
  }, [form]);
  useEffect(() => {
    registrationSourceRef.current = result?.result?.registered_from || workflowId || "";
  }, [result, workflowId]);

  const effectiveVectorStyle = effectiveDrawVectorStyle(form.vector_style, {
    hasSceneImages,
    surfaceOnly: isSurfaceOnlyLibMat,
  });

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

  const layersSig = drawLayersSignature(layersState, canvasElements, {
    layerRecs,
    airCapability,
    engraveVectorStyle: engraveLayerStyle,
  });
  const buildDrawFormSig = (customOverride = null) => {
    const useCustom = customOverride ? Boolean(customOverride.customParams) : customParams;
    const effPower = customOverride ? customOverride.customPower : customPower;
    const effFeed = customOverride ? customOverride.customFeed : customFeed;
    const effPasses = customOverride ? customOverride.customPasses : customPasses;
    return drawGenerationSignature({ ...form, vector_style: effectiveVectorStyle }, {
      enabled: !hasAssignedLayers && useCustom,
      power: effPower,
      feed: effFeed,
      passes: effPasses,
      presetParams: !hasAssignedLayers && hasRec
        ? `${recPowerPct}/${recFeedMpm}/${recPasses}${recPixelSizeMm != null ? `/${recPixelSizeMm}` : ""}`
        : "",
      pixelSizeMm: !hasAssignedLayers && hasRec ? recPixelSizeMm : null,
      vectorRasterFallback,
      workArea: `${maxWidthMm}x${maxHeightMm}`,
      targetKey: machineParamSignature(
        recParamSource,
        ...(hasAssignedLayers ? Object.values(layerRecs || {}).map((rec) => rec?.rawRec?.param_source) : []),
      ),
      ...(layersSig ? { layersSig } : {}),
      // 矢量看填充设置与选区，光栅扫描（含插入图片触发光栅回退）看过扫描 / 双向 / 扫描偏移（自动过扫描随机器加速度变）
      fill: hasAssignedLayers
        ? (() => {
            const sig = drawLayersFillSignature(fillSettings, {
              hasImageLayer: layersMembership.counts.image > 0,
              hasEngraveLayer: layersMembership.counts.engrave > 0,
              hasCutLayer: layersMembership.counts.cut > 0,
              engraveStyle: engraveLayerStyle,
            });
            return sig ? sig + JSON.stringify(motionPayload) : "";
          })()
        : drawMode === "vector" && !vectorRasterFallback
          ? fillSettingsSignature(fillSettings, drawVectorLayerFlags(effectiveVectorStyle)) + JSON.stringify(motionPayload) + (selectedOnly ? `|sel:${selectionKey}` : "")
          : drawMode === "raster" || vectorRasterFallback
            ? rasterScanSignature(fillSettings) + JSON.stringify(motionPayload)
            : "",
    }, hasAssignedLayers && layersMembership.counts.image > 0 ? "image" : engraveRoute);
  };
  const currentFormSig = buildDrawFormSig();
  const previewStale = Boolean(workflowId) && isDrawPreviewStale(previewSnap, {
    sceneRev,
    formSig: currentFormSig,
  });
  const previewStaleRef = useRef(previewStale);
  previewStaleRef.current = previewStale;

  const web = result?.result?.web || {};
  const lab = result?.result?.draw_lab || {};
  const rawJobSummary = lab.job_summary || null;
  const jobSummary = rawJobSummary
    ? {
        ...rawJobSummary,
        power_scale:
          rawJobSummary.power_scale
          ?? result?.result?.artifacts?.actual_params?.power_scale
          ?? materialLibrary?.power_scale
          ?? 1000,
      }
    : null;
  const canActOnWorkflow = Boolean(workflowId);
  const hostReady = drawTargetReady(form);
  const nextActions = Array.isArray(result?.result?.next_actions) ? result.result.next_actions : [];
  const summaryAllowsSend = summaryAllowsConfirmSend(jobSummary, nextActions);
  const localDrawJobActive = isDrawJobActive({ result, workflowId, jobStatusUnknown, activeJobs });
  const externalBusy = isExternalMachineBusy(connectionStatus, localDrawJobActive || framingBusy);
  const externalReason = externalBusy ? externalMachineBusyReason(connectionStatus) : "";
  const canConfirmSend = canActOnWorkflow && !previewStale && hostReady && summaryAllowsSend && !externalBusy;

  function updateForm(key, value) {
    if (key === "connection_mode") {
      setConnectionMode(value);
      return;
    }
    if (key === "port") {
      setSerialPort(value);
      return;
    }
    if (key === "baudrate") {
      setBaudrate(value);
      return;
    }
    if (key === "network_host") {
      setNetworkHost(value);
      return;
    }
    if (key === "network_telnet_port") {
      setTelnetPort(value);
      return;
    }
    dirtyFormKeysRef.current.add(key);
    setForm((current) => ({ ...current, [key]: value }));
  }

  function handleThicknessSelectChange(value) {
    updateForm("thickness_mm", value);
  }

  function startDrawJobPolling(
    targetWorkflowId,
    inFlight,
    { waitForApproval = false, initialStatus = "", initialUpdatedAt = 0, expiresAt = 0 } = {},
  ) {
    inFlight.stop?.();
    let awaitingApproval = Boolean(waitForApproval);
    const launchId = typeof inFlight.launchId === "string" ? inFlight.launchId : "";
    let pollState = {
      id: targetWorkflowId,
      kind: "workflow",
      status: awaitingApproval ? "pending" : "sending",
      progress: null,
      launchId,
      awaitingLaunch: Boolean(inFlight.awaitingLaunch),
      launchConfirmedStarted: !inFlight.awaitingLaunch && !awaitingApproval,
      connectionLost: Boolean(inFlight.awaitingLaunch),
    };
    const stop = startJobPolling(
      (signal) =>
        pollLaunchStatusAndVoid({
          launchId: awaitingApproval ? "" : launchId,
          allowVoid: Boolean(!awaitingApproval && pollState.awaitingLaunch && !pollState.launchConfirmedStarted),
          signal,
          fetchStatus: (sig) =>
            postJson(
              "/api/workflow",
              {
                action: "status",
                workflow_id: targetWorkflowId,
                ...(launchId ? { launch_id: launchId } : {}),
              },
              { signal: sig },
            ),
          voidLaunch: (lid, sig) =>
            postJson("/api/launches/void", { launch_id: lid, record_id: targetWorkflowId }, { signal: sig }),
        }),
      (res) => {
        if (awaitingApproval) {
          const wf = res?.ok && res?.data?.success ? res.data.result : null;
          if (!wf) {
            if (expiresAt > 0 && Date.now() / 1000 > expiresAt + 5) {
              stop();
              inFlightJobsRef.current.delete(targetWorkflowId);
              settleInFlight(targetWorkflowId);
            }
            return;
          }
          const rawStatus = wf.status || "";
          const updatedAt = Number(wf.updated_at) || 0;
          const startedNow =
            rawStatus === "sending"
            || rawStatus === "running"
            || rawStatus === "preparing"
            || (TERMINAL_STATUSES.has(rawStatus)
              && (rawStatus !== initialStatus || (initialUpdatedAt > 0 && updatedAt > initialUpdatedAt)));
          if (!startedNow) {
            if (expiresAt > 0 && Date.now() / 1000 > expiresAt + 5) {
              stop();
              inFlightJobsRef.current.delete(targetWorkflowId);
              settleInFlight(targetWorkflowId);
            }
            return;
          }
          awaitingApproval = false;
        }
        pollState = applyJobPoll(pollState, targetWorkflowId, "workflow", res);
        if (pollState.launchIndeterminate) {
          stop();
          inFlightJobsRef.current.delete(targetWorkflowId);
          settleInFlight(targetWorkflowId);
          setIndeterminateWorkflowIds((prev) => {
            const next = new Set(prev);
            next.add(targetWorkflowId);
            return next;
          });
          setRepeatSend((current) => {
            const fp = String(
              res?.data?.result?.draw_lab?.content_fingerprint
              || result?.result?.draw_lab?.content_fingerprint
              || current.currentFingerprint
              || "",
            ).trim().toLowerCase();
            if (/^[0-9a-f]{64}$/.test(fp)) {
              const storage = safeBrowserStorage();
              try {
                storage?.setItem?.(LAST_ACCEPTED_FINGERPRINT_KEY, fp);
              } catch {
                // ignore storage errors
              }
              return { ...current, lastAcceptedFingerprint: fp, movedMaterialAcknowledged: false };
            }
            return { ...current, movedMaterialAcknowledged: false };
          });
          if (workflowIdRef.current === targetWorkflowId) {
            setJobStatusUnknown(false);
            const msg = launchIndeterminateMessage(pollState);
            setStatus(msg);
            void showAlert(msg, { title: "无法确认是否启动 · 请现场核实", tone: "warning" });
          }
          return;
        }
        if (pollState.launchVoidConfirmed) {
          stop();
          inFlightJobsRef.current.delete(targetWorkflowId);
          settleInFlight(targetWorkflowId);
          if (workflowIdRef.current === targetWorkflowId) {
            setJobStatusUnknown(false);
            const msg = launchNotStartedMessage(pollState);
            setStatus(msg);
            void showAlert(msg, {
              title: pollState.launchState === "rejected" ? "发送未启动" : "没有发出去 · 可以重试",
              tone: "warning",
            });
          }
          return;
        }
        const terminal = TERMINAL_STATUSES.has(pollState.status);
        if (terminal) {
          stop();
          inFlightJobsRef.current.delete(targetWorkflowId);
          settleInFlight(targetWorkflowId);
        }
        // 换预览只切换展示，原作业仍跟踪到终态，供隐藏画板急停。
        if (workflowIdRef.current !== targetWorkflowId) return;
        if (pollState.connectionLost) {
          setJobStatusUnknown(true);
          setStatus(jobSafetyNotice(pollState));
          return;
        }
        setJobStatusUnknown(false);
        if (res?.ok && res.data) {
          setResult(res.data);
          const sr = res.data.result?.launch?.send_result || res.data.result?.send_result || {};
          if (pollState.progress && pollState.progress.total > 0) {
            const pct = Math.min(100, Math.round((pollState.progress.sent / pollState.progress.total) * 100));
            setStatus(
              sr.phase === "awaiting_completion"
                ? `刀路已传输 100%，等待机器执行停稳…`
                : sr.mode === "sd_offline"
                  ? pct === 0
                    ? "正在上传并校验 SD 脱机文件哈希…"
                    : `正在 SD 脱机加工：${pct}%（${pollState.progress.sent} / ${pollState.progress.total} 行）`
                  : `正在雕刻下发：${pct}%（${pollState.progress.sent} / ${pollState.progress.total} 行）`,
            );
          }
        }
        if (terminal) {
          if (pollState.status === "completed") {
            setStatus("雕刻已完成（控制器空闲状态已核验）");
          } else if (pollState.status === "cancelled") {
            setStatus("任务已取消，请到设备旁确认实际停稳");
          } else {
            const err =
              res?.data?.result?.launch?.send_result?.error
              || res?.data?.result?.send_result?.error
              || "请检查设备状态";
            setStatus(`加工未完成：${err}`);
          }
        }
      },
    );
    inFlight.stop = stop;
  }

  // 严格模式审批卡批准执行、或全局活动作业表出现当前画板 workflow 时，自动接管状态轮询以便显示进度与取消任务按钮
  const startDrawJobPollingRef = useRef(null);
  startDrawJobPollingRef.current = startDrawJobPolling;
  useEffect(() => {
    const onApprovalExecuted = (event) => {
      const detail = event?.detail;
      const targetId = detail?.target_record;
      if (!targetId || targetId !== workflowIdRef.current) return;
      if (detail?.result && typeof detail.result === "object") {
        setJobStatusUnknown(false);
        setResult((prev) => ({
          success: true,
          result: {
            ...(prev?.result || {}),
            ...detail.result,
          },
        }));
      }
      setStatus("桌面审批已批准，正在同步加工进度...");
      const existing = inFlightJobsRef.current.get(targetId);
      const approvedTarget = estopTargetFromDescription(detail?.result?.send_result?.target) || estopTargetArgs(formRef.current);
      const inFlight = existing || { jobId: targetId, target: approvedTarget };
      inFlightJobsRef.current.set(targetId, inFlight);
      trackInFlight(targetId, inFlight.target);
      startDrawJobPollingRef.current?.(targetId, inFlight);
    };
    window.addEventListener("moss:approval-executed", onApprovalExecuted);
    return () => window.removeEventListener("moss:approval-executed", onApprovalExecuted);
  }, []);

  useEffect(() => {
    if (!workflowId || !Array.isArray(activeJobs) || activeJobs.length === 0) return;
    const matched = activeJobs.some(
      (job) => (job?.workflowId || job?.workflow_id || job?.jobId || job?.job_id) === workflowId,
    );
    if (!matched || inFlightJobsRef.current.has(workflowId)) return;
    const inFlight = { jobId: workflowId, target: estopTargetArgs(formRef.current) };
    inFlightJobsRef.current.set(workflowId, inFlight);
    trackInFlight(workflowId, inFlight.target);
    startDrawJobPollingRef.current?.(workflowId, inFlight);
  }, [workflowId, activeJobs]);

  async function generatePreview() {
    if (busy) {
      setStatus("正在导出并解算画板预览，请勿重复点击...");
      return;
    }
    if (workflowId && !previewStale) {
      const ok = await showConfirm("当前画布和参数没有变化且已生成过预览，确认要重新生成吗？", {
        title: "重新生成确认",
        confirmText: "重新生成预览",
        cancelText: "保留当前预览",
      });
      if (!ok) return;
    }
    setFramingNote("");
    const dimCheck = validateDrawDimensions(form, { maxWidthMm, maxHeightMm });
    if (dimCheck.error) {
      setStatus(`成品尺寸有误：${dimCheck.error}`);
      void showAlert(dimCheck.error, { title: "成品尺寸超出雕刻范围", tone: "warning" });
      return;
    }
    const manual = !hasAssignedLayers
      ? manualParamsPayload({
          enabled: customParams,
          powerPercent: customPower,
          feedRate: customFeed,
          passes: customPasses,
        })
      : null;
    if (manual?.error) {
      setStatus(`自定义参数有误：${manual.error}`);
      void showAlert(manual.error, { title: "自定义参数不对", tone: "warning" });
      return;
    }

    if (hasAssignedLayers) {
      for (const [kind, label] of [["image", "图片雕刻"], ["engrave", "矢量雕刻"], ["cut", "切割"]]) {
        if ((layersMembership.counts[kind] || 0) === 0) continue;
        const rec = resolveLayerRecommendation(kind, layerRecs);
        const checked = validateLayerParams(layersState[kind], rec);
        if (!checked.valid) {
          const msg = `${label}层参数有误：${checked.firstError}`;
          setStatus(msg);
          void showAlert(msg, { title: "图层参数不对", tone: "warning" });
          return;
        }
      }
    }

    const formSigSnapshot = currentFormSig;
    const modeSnapshot = drawMode;
    // 矢量带整套填充设置；光栅扫描带扫描子集（过扫描、双向、扫描偏移表）与转换方式；只刻选中的图形只在矢量下可用
    const fillPayload = hasAssignedLayers
      ? ((layersMembership.counts.engrave > 0 || layersMembership.counts.cut > 0)
        ? fillSettingsPayload(fillSettings, {
            withFill: layersMembership.counts.engrave > 0 && engraveLayerStyle === "fill",
            withCut: layersMembership.counts.cut > 0,
          })
        : layersMembership.counts.image > 0
          ? rasterScanPayload(fillSettings)
          : {})
      : modeSnapshot === "vector" && !vectorRasterFallback
        ? fillSettingsPayload(fillSettings, drawVectorLayerFlags(effectiveVectorStyle))
        : modeSnapshot === "raster" || vectorRasterFallback
          ? rasterScanPayload(fillSettings)
          : {};
    const imagePayload = (hasAssignedLayers ? layersMembership.counts.image > 0 : modeSnapshot === "raster")
      ? drawRasterImagePayload(form)
      : {};
    const selection = !hasAssignedLayers && selectedOnly && modeSnapshot === "vector" && !vectorRasterFallback
      ? selectedElementIds(excalidrawAPI?.getAppState?.())
      : [];
    if (imagePayload.error) {
      setStatus(`转图片设置有误：${imagePayload.error}`);
      void showAlert(imagePayload.error, { title: "转图片设置不对", tone: "warning" });
      return;
    }
    if (!hasAssignedLayers && selectedOnly && modeSnapshot === "vector" && !vectorRasterFallback && selection.length === 0) {
      setStatus("请先在画布上选中要刻的图形，或取消“只刻选中的图形”");
      void showAlert("请先在画布上选中要刻的图形（可框选或按住 Shift 多选），或取消勾选“只刻选中的图形”。", {
        title: "没有选中图形",
        tone: "warning",
      });
      return;
    }
    if (fillPayload.error) {
      setStatus(`填充设置有误：${fillPayload.error}`);
      void showAlert(fillPayload.error, { title: "填充设置不对", tone: "warning" });
      return;
    }
    const actionSeq = ++previewActionSeqRef.current;
    previewBusySeqRef.current = actionSeq;
    setBusy(true);
    setStatus("导出画板中...");
    try {
      const liveSceneElements = excalidrawAPI?.getSceneElements?.() || canvasElements;
      const liveMembership = resolveDrawLayersMembership(layersStateRef.current, liveSceneElements);
      const { blob, scene, activeElements, rasterBlob, rasterFrame } = await exportScene({
        forLaser: true,
        ...(liveMembership.hasAssignedLayers
          ? {
              exportElementsOverride: liveMembership.assignedElements,
              rasterLayerElements: liveMembership.members.image,
            }
          : {}),
      });
      const revSnapshot = computeSceneRevision(activeElements);
      // 大体积画板导图（>= 128 KiB）优先走原始二进制直传 `/api/upload/raw?purpose=draw`
      // （落入 generated_assets/ 并加 draw-up- 前缀，绝不顶替用户 uploads/ 的语音“最近图片”）；
      // 小图或直传不可用时自动保持内联 `image_data_url` 兼容
      const RAW_UPLOAD_THRESHOLD_BYTES = 128 * 1024;
      const prepareImageInput = async (srcBlob, filename) => {
        if (!srcBlob) return { dataUrl: null, file: null };
        if (srcBlob.size >= RAW_UPLOAD_THRESHOLD_BYTES) {
          try {
            const uploaded = await uploadRawFile(srcBlob, filename, { purpose: "draw" });
            const savedPath = uploaded.ok && uploaded.data?.success ? uploaded.data.result?.file_path : "";
            if (savedPath) {
              return { dataUrl: null, file: savedPath };
            }
          } catch {
            // 直传异常时回退为内联 Base64，不阻断预览
          }
        }
        return { dataUrl: await blobToDataUrl(srcBlob), file: null };
      };
      const [mainImageInput, rasterImageInput] = await Promise.all([
        prepareImageInput(blob, "draw-canvas.png"),
        prepareImageInput(rasterBlob, "draw-raster-layer.png"),
      ]);
      if (previewActionSeqRef.current !== actionSeq) return;
      const built = buildDrawPreviewRequest({
        form,
        mode: modeSnapshot,
        effectiveVectorStyle,
        maxWidthMm,
        maxHeightMm,
        imageDataUrl: mainImageInput.dataUrl,
        imageFile: mainImageInput.file,
        scene,
        elements: activeElements,
        layersState: layersStateRef.current,
        layerRecs,
        airCapability,
        rasterImageDataUrl: rasterImageInput.dataUrl,
        rasterImageFile: rasterImageInput.file,
        rasterFrame,
        imagePayload,
        fillPayload,
        fillSettings,
        materialApplied,
        motionPayload,
        selection,
        manualParams: manual,
      });
      if (built.error) {
        setStatus(built.error);
        void showAlert(built.error, { title: "图层设置不对", tone: "warning" });
        return;
      }
      setStatus("上传并生成预览中...");
      const res = await postJson("/api/draw/preview", built.payload);
      if (previewActionSeqRef.current !== actionSeq) return;
      const data = res.data || { success: false, result: `HTTP ${res.status}` };
      setJobStatusUnknown(false);
      setResult(data);
      const nextWorkflowId = res.ok && data.success
        ? data?.result?.workflow_id || data?.result?.workflow?.workflow_id || ""
        : "";
      setWorkflowId(nextWorkflowId);
      setConfirmOpen(false);
      if (res.ok && data.success) {
        setPreviewSnap({ sceneRev: revSnapshot, formSig: formSigSnapshot });
        openDrawer("send");
        const fingerprint = data?.result?.draw_lab?.content_fingerprint || "";
        setRepeatSend((current) => applyPreviewFingerprintSuccess(current, fingerprint));
        // 未填尺寸且超出机器幅面时后端会等比缩小，并说明缩到多大（2026-11-06）
        const artifacts = data.result?.artifacts || {};
        setStatus([
          data.result?.speech || "预览已生成",
          built.unassignedNotice ? `未归层元素提示：${built.unassignedNotice}` : "",
          artifacts.layer_note,
          artifacts.fit_note,
          artifacts.vector_note,
          artifacts.route_note,
          artifacts.selection_note,
          fillResultNote(artifacts.fill_options, artifacts.removed_duplicates, artifacts.cut_options),
          timeEstimateNote(artifacts.time_estimate),
        ].filter(Boolean).join("；"));
      } else {
        setPreviewSnap(null);
        setStatus((typeof data.result === "string" && data.result) || "预览失败");
      }
    } catch (error) {
      if (previewActionSeqRef.current !== actionSeq) return;
      setStatus(`失败：${error.message || error}`);
      setResult({ success: false, result: String(error.message || error) });
    } finally {
      // 结果可能已被采纳的对位 / 调参任务作废（序号不符），busy 仍由本次复位；只有更新的预览接手时才留给它
      if (previewBusySeqRef.current === actionSeq) {
        previewBusySeqRef.current = 0;
        setBusy(false);
      }
    }
  }

  function blockIfDrawDeviceUnavailable(title) {
    const liveForm = formRef.current;
    const liveStatus = connectionStatusRef.current;
    const mismatchMsg = connectedChannelMismatchReason(liveStatus, liveForm);
    if (mismatchMsg) {
      setStatus(mismatchMsg);
      void showAlert(mismatchMsg, { title, tone: "warning" });
      return true;
    }
    if (isExternalMachineBusy(liveStatus, inFlightJobsRef.current.size > 0)) {
      const reason = externalMachineBusyReason(liveStatus);
      setStatus(reason);
      void showAlert(reason, { title: "激光机正在运行", tone: "warning" });
      return true;
    }
    return false;
  }

  function openSendConfirmation() {
    if (!workflowId) return;
    if (previewStale) {
      setStatus("画布或参数已改动，请先重新生成预览后再发送");
      void showAlert("画布图形或左侧参数已改动，当前预览仍是上一版旧图；请先点击「重新生成预览」。", {
        title: "预览已过期",
        tone: "warning",
      });
      return;
    }
    if (!hostReady) {
      setStatus(drawTargetMissingText(form));
      return;
    }
    if (!summaryAllowsSend) {
      setStatus("当前预览不可发送：材料参数未验证或服务端未提供 confirm_send");
      return;
    }
    if (blockIfDrawDeviceUnavailable("发送失败 · 所选通道未连接")) return;
    if (!canSubmitConfirmSend(repeatSend) || (indeterminateWorkflowIdsRef.current.has(workflowId) && !repeatSend.movedMaterialAcknowledged)) {
      setStatus("相同图案或上次状态未确认时再次发送前，请勾选“我已经换了料，或挪了位置”");
    }
    confirmDryRunRef.current = isDryRunEnabled(dryRunStatusRef.current);
    setConfirmOpen(true);
  }

  async function confirmSend(offlineSd = false) {
    const form = formRef.current;
    if (!workflowId || !drawTargetReady(form)) {
      setStatus(workflowId ? drawTargetMissingText(form) : "请先生成预览");
      return;
    }
    if (previewStale) {
      setConfirmOpen(false);
      setStatus("画布或参数已改动，请先重新生成预览后再发送");
      return;
    }
    if (!summaryAllowsSend) {
      setStatus("当前预览不可发送：材料参数未验证或服务端未提供 confirm_send");
      return;
    }
    if (!canSubmitConfirmSend(repeatSend) || (indeterminateWorkflowIdsRef.current.has(workflowId) && !repeatSend.movedMaterialAcknowledged)) {
      setStatus("相同图案或上次状态未确认时再次发送前，请勾选“我已经换了料，或挪了位置”");
      return;
    }
    const dryRunAtConfirm = confirmDryRunRef.current ?? isDryRunEnabled(dryRunStatusRef.current);
    const dryRunMismatch = dryRunChangedDuringConfirmReason(dryRunAtConfirm, dryRunStatusRef.current);
    if (dryRunMismatch) {
      setConfirmOpen(false);
      setStatus(dryRunMismatch);
      void showAlert(dryRunMismatch, { title: "空跑状态已变化 · 拦截发送", tone: "warning" });
      return;
    }
    if (inFlightJobsRef.current.has(workflowId)) return;
    if (blockIfDrawDeviceUnavailable("发送失败 · 所选通道未连接")) {
      setConfirmOpen(false);
      return;
    }
    setFramingNote("");
    setBusy(true);
    setStatus(offlineSd ? "提交脱机离线加工..." : "提交确认发送...");
    const launchId = createLaunchId();
    const inFlight = { jobId: workflowId, target: estopTargetArgs(form) };
    inFlight.launchId = launchId;
    inFlight.awaitingLaunch = false;
    inFlightJobsRef.current.set(workflowId, inFlight);
    trackInFlight(workflowId, inFlight.target);
    try {
      const res = await postJson(
        "/api/workflow",
        buildConfirmSendPayload(workflowId, drawConnectionPayload(form), {
          launch_id: launchId,
          offline_sd: Boolean(offlineSd) && !isSerial(form),
          run_in_background: true,
          wait_for_response: true,
          ...(dryRunAtConfirm ? { require_dry_run: true } : {}),
        }),
      );
      const data = res.data || { success: false, result: `HTTP ${res.status}` };
      setConfirmOpen(false);
      if (isApprovalRequiredResponse(res)) {
        setStatus(approvalPendingMessage(res, "发送任务"));
        startDrawJobPolling(workflowId, inFlight, {
          waitForApproval: true,
          initialStatus: result?.result?.status || "",
          initialUpdatedAt: Number(result?.result?.updated_at) || 0,
          expiresAt: Number(data?.result?.expires_at) || 0,
        });
      } else if (res.status === 0) {
        inFlight.awaitingLaunch = true;
        setJobStatusUnknown(true);
        setStatus("状态未知：发送结果未知，正在按启动编号核实。取消任务与顶栏急停仍可使用。");
        startDrawJobPolling(workflowId, inFlight);
      } else {
        setJobStatusUnknown(false);
        const sendError = parseConfirmSendError({ status: res.status, data }, "发送被拒绝");
        const isMachineMismatch = sendError.kind === "preview_machine_mismatch";
        if (!isMachineMismatch) {
          setResult(data);
        }
        const safeData = res.ok ? data : { ...data, success: false };
        setRepeatSend((current) => applyConfirmSendResponse(current, safeData, safeBrowserStorage()));
        if (isNestedSenderAccepted(safeData)) {
          const fp = String(result?.result?.draw_lab?.content_fingerprint || repeatSend.currentFingerprint || "").trim().toLowerCase();
          if (/^[0-9a-f]{64}$/.test(fp)) {
            localSessionAcceptedRef.current = true;
            syncDrawStateToBackend({ last_accepted_fingerprint: fp });
          }
        }
        if (res.ok && data.success) {
          setIndeterminateWorkflowIds((prev) => {
            if (!prev.has(workflowId)) return prev;
            const next = new Set(prev);
            next.delete(workflowId);
            return next;
          });
          const resolvedTarget = estopTargetFromDescription(data.result?.send_result?.target);
          if (resolvedTarget) trackInFlight(workflowId, resolvedTarget);
          const sendWarnings = extractConfirmSendWarnings(data);
          const baseMsg = data.result?.speech || (offlineSd ? "已启动 SD 脱机加工，正在同步进度..." : "已开始雕刻下发，正在同步进度...");
          setStatus(sendWarnings.length > 0 ? `${baseMsg}；⚠️ ${sendWarnings.join("；")}` : baseMsg);
          startDrawJobPolling(workflowId, inFlight);
        } else {
          setStatus(sendError.message);
          if (isMachineMismatch) {
            void showAlert(sendError.message, { title: sendError.title, tone: "warning" });
          }
        }
      }
    } catch (error) {
      inFlight.awaitingLaunch = true;
      setJobStatusUnknown(true);
      setStatus(`状态未知：发送请求异常（${error.message || error}），正在按启动编号核实；必要时请点取消任务或顶栏急停。`);
      startDrawJobPolling(workflowId, inFlight);
    } finally {
      if (!inFlight.stop) {
        inFlightJobsRef.current.delete(workflowId);
        settleInFlight(workflowId);
      }
      setBusy(false);
    }
  }

  async function resumeWorkflow() {
    if (inFlightJobsRef.current.has(workflowId)) return undefined;
    return runExclusive(resumeFlowRef, async () => {
    if (!workflowId || !hostReady) {
      setStatus(workflowId ? drawTargetMissingText(form) : "请先生成预览");
      return;
    }
    if (previewStale) {
      setStatus("画布或参数已改动，当前中断任务已过期，请先重新生成预览");
      void showAlert("画布或左侧参数已修改，禁止在旧刀路上直接断点续雕！请先点击「重新生成预览」。", {
        title: "预览已过期 · 拦截续雕",
        tone: "warning",
      });
      return;
    }
    const sendProgress = sendProgressFromResult(result?.result?.send_result);
    if (!canResumeJob(sendProgress, result?.result?.status, dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined)) return;
    if (inFlightJobsRef.current.has(workflowId)) return;
    if (blockIfDrawDeviceUnavailable("断点续雕失败 · 所选通道未连接")) return;
    const expectedTargetKey = connectionTargetKey(formRef.current);
    const dryRunAtConfirm = isDryRunEnabled(dryRunStatusRef.current);

    const startLine = getResumeStartLine(sendProgress);
    const safetyWarning = resolveSoftLimitSendWarning(form, undefined, connectionStatus);
    const resumePrompt = workbenchResumeSendPrompt({
      workflow: result?.result,
      material: form.material,
      thickness: form.thickness_mm,
      targetLabel: drawTargetLabel(form),
      startLine,
      totalLines: sendProgress.total,
      safetyWarning,
      sendWarnings: sendProgress?.warnings,
      dryRunStatus,
      forceRepeat: indeterminateWorkflowIdsRef.current.has(workflowId),
    });
    const confirmed = await showConfirm(resumePrompt.message, {
      title: resumePrompt.title,
      tone: "warning",
      danger: resumePrompt.danger,
      requireCheck: resumePrompt.requireCheck,
      confirmText: resumePrompt.confirmText,
      cancelText: "取消",
    });
    if (!confirmed) {
      setStatus("已取消断点续雕确认，机器未启动");
      return;
    }
    const resumeDryRunMismatch = dryRunChangedDuringConfirmReason(dryRunAtConfirm, dryRunStatusRef.current);
    if (resumeDryRunMismatch) {
      setStatus(resumeDryRunMismatch);
      void showAlert(resumeDryRunMismatch, { title: "空跑状态已变化 · 拦截续雕", tone: "warning" });
      return;
    }
    if (previewStaleRef.current || workflowIdRef.current !== workflowId) {
      setStatus("确认期间画布或参数已变更，已拦截断点续雕，请先重新生成预览");
      return;
    }
    if (inFlightJobsRef.current.has(workflowId)) return;
    if (blockIfDrawDeviceUnavailable("断点续雕失败 · 所选通道未连接")) return;
    const liveForm = formRef.current;
    if (connectionTargetKey(liveForm) !== expectedTargetKey || !drawTargetReady(liveForm)) {
      const msg = "确认期间目标设备已变更，已拦截断点续雕，请核对设备后再试";
      setStatus(msg);
      void showAlert(msg, { title: "目标设备已变更 · 拦截续雕", tone: "warning" });
      return;
    }

    setFramingNote("");
    setBusy(true);
    setStatus(`正在从第 ${startLine} 行发起断点续雕...`);
    const launchId = createLaunchId();
    const inFlight = { jobId: workflowId, target: estopTargetArgs(liveForm) };
    inFlight.launchId = launchId;
    inFlight.awaitingLaunch = false;
    inFlightJobsRef.current.set(workflowId, inFlight);
    trackInFlight(workflowId, inFlight.target);
    try {
      const res = await postJson("/api/workflow", {
        action: "resume",
        workflow_id: workflowId,
        confirmed: true,
        launch_id: launchId,
        ...(dryRunAtConfirm ? { require_dry_run: true } : {}),
        ...drawConnectionPayload(liveForm),
        run_in_background: true,
        wait_for_response: true,
      });
      const data = res.data || { success: false, result: `HTTP ${res.status}` };
      if (isApprovalRequiredResponse(res)) {
        setStatus(approvalPendingMessage(res, "断点续雕"));
        startDrawJobPolling(workflowId, inFlight, {
          waitForApproval: true,
          initialStatus: result?.result?.status || "",
          initialUpdatedAt: Number(result?.result?.updated_at) || 0,
          expiresAt: Number(data?.result?.expires_at) || 0,
        });
        return;
      }
      if (res.status === 0) {
        inFlight.awaitingLaunch = true;
        setJobStatusUnknown(true);
        setStatus("状态未知：断点续雕请求结果未知，正在按启动编号核实，请勿重复续雕；必要时请点取消任务或顶栏急停。");
        startDrawJobPolling(workflowId, inFlight);
        return;
      }
      setJobStatusUnknown(false);
      setResult(data);
      if (res.ok && data.success) {
        setIndeterminateWorkflowIds((prev) => {
          if (!prev.has(workflowId)) return prev;
          const next = new Set(prev);
          next.delete(workflowId);
          return next;
        });
        const resolvedTarget = estopTargetFromDescription(data.result?.send_result?.target);
        if (resolvedTarget) trackInFlight(workflowId, resolvedTarget);
        const sendWarnings = Array.isArray(data.result?.send_result?.warnings)
          ? data.result.send_result.warnings.filter((w) => typeof w === "string" && w.trim())
          : [];
        const baseMsg = data.result?.speech || `断点续雕已启动：正在从第 ${startLine} 行继续执行...`;
        setStatus(sendWarnings.length > 0 ? `${baseMsg}；⚠️ ${sendWarnings.join("；")}` : baseMsg);
        startDrawJobPolling(workflowId, inFlight);
      } else {
        setStatus((typeof data.result === "string" && data.result) || "断点恢复失败");
      }
    } catch (error) {
      inFlight.awaitingLaunch = true;
      setJobStatusUnknown(true);
      setStatus(`状态未知：断点续雕请求异常（${error.message || error}），正在按启动编号核实；必要时请点取消任务或顶栏急停。`);
      startDrawJobPolling(workflowId, inFlight);
    } finally {
      if (!inFlight.stop) {
        inFlightJobsRef.current.delete(workflowId);
        settleInFlight(workflowId);
      }
      setBusy(false);
    }
    });
  }

  async function runFraming() {
    if (busy || framingBusy) return undefined;
    return runExclusive(framingFlowRef, async () => {
      if (busy || framingBusy) return;
    if (previewStale) {
      setStatus("画布或参数已改动，请先重新生成预览后再走边框");
      return;
    }
    if (!hostReady) {
      setStatus(drawTargetMissingText(form));
      return;
    }
    if (blockIfDrawDeviceUnavailable("走边框失败 · 所选通道未连接")) return;
    const expectedTargetKey = connectionTargetKey(formRef.current);
    // 两点对位结果的范围相对第 2 个标记点（frame_mm，可为负）；普通画板任务以激光头为左下角
    const extent = drawFramingExtent(result?.result);
    if (!extent) {
      setStatus("当前任务没有可走的边框范围");
      return;
    }
    const { width, height, frame } = extent;
    const registered = Boolean(result?.result?.registration);
    // 走边框会实际移动机器，单击不得直接执行（2026-11-05 用户决定）；一律不出光（r47）
    const outline = framingShape === "hull" ? framingOutline(result?.result?.artifacts) : null;
    const outlineErr = outline ? drawFramingOutlineError(width, height, outline, frame) : null;
    if (outlineErr) {
      setStatus(outlineErr);
      return;
    }
    const payload = buildDrawFramingPayload(form, width, height, outline, frame);
    const effectiveWidth = payload.max_x - payload.min_x;
    const effectiveHeight = payload.max_y - payload.min_y;
    const confirmed = await showConfirm(
      framingConfirmText(form, effectiveWidth, effectiveHeight, outline?.length || 0, registered),
      {
        title: "确认走边框（机器将移动）",
        tone: "warning",
        confirmText: "开始走边框",
        cancelText: "取消",
      },
    );
    if (!confirmed) {
      setStatus("已取消走边框，机器未移动");
      return;
    }
    if (previewStaleRef.current || workflowIdRef.current !== workflowId) {
      setStatus("确认期间画布或参数已变更，已拦截走边框，请先重新生成预览");
      return;
    }
    if (blockIfDrawDeviceUnavailable("走边框失败 · 所选通道未连接")) return;
    if (connectionTargetKey(formRef.current) !== expectedTargetKey || !drawTargetReady(formRef.current)) {
      const msg = "确认期间目标设备已变更，已拦截走边框，请核对设备后再试";
      setStatus(msg);
      void showAlert(msg, { title: "目标设备已变更 · 拦截走边框", tone: "warning" });
      return;
    }
    setBusy(true);
    setFramingBusy(true);
    setFramingNote("正在沿作品外框移动激光头对位（激光关闭）…");
    setStatus("正在走边框（激光关闭，只移动激光头）…顶栏急停可随时停止");
    try {
      // 默认不出光；附带 relative_to_head: true 以当前激光头位置为左下角起点（与正式雕刻同一参照）
      const res = await postJson("/api/device/framing", payload);
      setStatus(formatFramingStatus(res, effectiveWidth, effectiveHeight));
      if (isApprovalRequiredResponse(res)) {
        setFramingNote("边框对位请求已提交，正在等待桌面端批准");
      } else if (res?.ok && res?.data?.success) {
        setFramingNote(
          res?.data?.result?.dry_run
            ? "走边框已完成（空跑模式已拦截出光），可核对位置后点「确认发送」"
            : "边框对位移动已完成，可核对位置后点「确认发送」",
        );
      } else {
        setFramingNote("边框对位未完成，请核对上方提示与设备连接");
      }
    } catch (e) {
      setStatus(`走边框请求失败：${e.message || e}`);
      setFramingNote("边框对位请求失败，请检查设备连接");
    } finally {
      setFramingBusy(false);
      setBusy(false);
    }
    });
  }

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

  // 两点对位生成的新任务（带画板视图、指回原画板任务）：换成当前任务，画布与参数快照不变，
  // 改了画布或参数照样判为过期；尚未发送，发送仍走本页确认框与重复发送防呆
  function adoptRegistered(record) {
    // 对位请求返回前重新生成了画板预览时，迟到的结果指向旧任务，不能顶替新任务
    const adopted = adoptRegisteredDrawRecord(record, registrationSourceRef.current);
    if (adopted.error) {
      setStatus(adopted.error);
      void showAlert(adopted.error, { title: "对位结果不能用于画板", tone: "warning" });
      return;
    }
    const guard = checkDerivedDrawAdoption({
      workflow: record,
      currentWorkflowId: registrationSourceRef.current || workflowId,
      previewSnap,
      previewStale,
    });
    if (!guard.ok) {
      setStatus(guard.reason);
      void showAlert(guard.reason, { title: "对位结果已过期", tone: "warning" });
      return;
    }
    previewActionSeqRef.current += 1;
    setJobStatusUnknown(false);
    setWorkflowId(adopted.workflowId);
    setResult(adopted.result);
    setPreviewSnap(guard.inheritedSnap);
    setConfirmOpen(false);
    setRepeatSend((current) => applyPreviewFingerprintSuccess(current, adopted.fingerprint));
    setStatus(adopted.status);
  }

  async function cancelWorkflow() {
    if (!workflowId) return;
    const confirmed = await showConfirm(
      "确认取消当前画板任务吗？若设备正在雕刻，将停止后续发送并请求安全停机（紧急情况请直接按顶栏红色「急停 0x18」或机器实体急停）。",
      {
        title: "确认取消任务",
        tone: "warning",
        confirmText: "取消任务",
        cancelText: "保留",
      },
    );
    if (!confirmed) return;
    setFramingNote("");
    setBusy(true);
    setStatus("提交取消...");
    try {
      const res = await postJson("/api/workflow", { action: "cancel", workflow_id: workflowId });
      const data = res.data || { success: false, result: `HTTP ${res.status}` };
      if (res.ok && data.success) {
        setJobStatusUnknown(false);
        setResult(data);
      }
      setStatus(
        res.ok && data.success
          ? data.result?.speech || "已更新"
          : (typeof data.result === "string" && data.result) || "操作失败",
      );
    } catch (error) {
      setStatus(`请求失败：${error.message || error}`);
    } finally {
      setBusy(false);
    }
  }

  // 一键清空画布（2026-11-18 用户要求）：先确认；清空前的画布记在 ref 里，按钮随即变成“撤销清空”，
  // 在画布上画了新东西后撤销失效。（Excalidraw 0.18 经 updateScene 的改动进不了它自己的撤销历史，
  // 实测 Cmd/Ctrl+Z 找不回，所以自己保存。）清空后本机保存的画布随 onChange 一起清掉，
  // 已生成的预览因画布变化自动标为过期，不会误发旧刀路
  async function clearCanvas() {
    if (!excalidrawAPI) return;
    const live = (excalidrawAPI.getSceneElements?.() || []).filter((el) => !el.isDeleted);
    if (live.length === 0) {
      setStatus("画布已经是空的");
      return;
    }
    const confirmed = await showConfirm(
      `清空画布上的全部 ${live.length} 个图形？清空后可以点工具栏的「撤销清空」找回。`,
      { title: "清空画布", tone: "warning", danger: true, confirmText: "清空", cancelText: "取消" },
    );
    if (!confirmed) return;
    clearedSceneRef.current = live;
    clearedLayersRef.current = layersStateRef.current;
    sceneDirtyRef.current = true;
    excalidrawAPI.updateScene({ elements: live.map((el) => newElementWith(el, { isDeleted: true })) });
    setHasSceneImages(false);
    setCanUndoClear(true);
    setStatus("画布已清空，点工具栏「撤销清空」可找回");
  }

  function undoClearCanvas() {
    const cleared = clearedSceneRef.current;
    if (!excalidrawAPI || !cleared) return;
    const savedLayers = clearedLayersRef.current;
    clearedSceneRef.current = null;
    clearedLayersRef.current = null;
    sceneDirtyRef.current = true;
    setCanUndoClear(false);
    const restored = cleared.map((el) => newElementWith(el, { isDeleted: false }));
    if (savedLayers) {
      layersStateRef.current = savedLayers;
      setLayersState(savedLayers);
    }
    excalidrawAPI.updateScene({ elements: restored });
    setCanvasElements(restored);
    setHasSceneImages(hasSceneImageElements(restored));
    setStatus(`已恢复清空前的 ${cleared.length} 个图形`);
  }

  // 采用加工反馈的调参建议：换成新生成的预览任务，尚未发送（若画布或参数已改，拦截并用原快照沿用签名）
  const adoptFeedbackWorkflow = (workflow) => {
    const guard = checkDerivedDrawAdoption({
      workflow,
      currentWorkflowId: workflowId,
      previewSnap,
      previewStale,
    });
    if (!guard.ok) {
      setStatus(guard.reason);
      void showAlert(guard.reason, { title: "不能采用反馈调参", tone: "warning" });
      return;
    }
    previewActionSeqRef.current += 1;
    const fbInputs = !hasAssignedLayers ? drawFeedbackInputs(workflow) : null;
    if (fbInputs) {
      setCustomParams(true);
      setCustomPower(fbInputs.customPower);
      setCustomFeed(fbInputs.customFeed);
      setCustomPasses(fbInputs.customPasses);
    }
    const nextSnap = fbInputs
      ? { ...guard.inheritedSnap, formSig: buildDrawFormSig(fbInputs) }
      : guard.inheritedSnap;
    setWorkflowId(workflow.workflow_id);
    setResult({ success: true, result: workflow });
    setPreviewSnap(nextSnap);
    setConfirmOpen(false);
    setRepeatSend((current) => applyPreviewFingerprintSuccess(current, workflow.draw_lab?.content_fingerprint || ""));
    setStatus("调参预览已生成，尚未发送");
  };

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
          originNote={result?.result?.registration ? drawOriginNote(result.result) : ""}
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
