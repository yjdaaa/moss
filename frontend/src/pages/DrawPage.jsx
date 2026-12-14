import React, { useCallback, useEffect, useRef, useState } from "react";
import { convertToExcalidrawElements, Excalidraw, MainMenu, newElementWith } from "@excalidraw/excalidraw";
import "@excalidraw/excalidraw/index.css";
import {
  Download,
  Eye,
  FileJson,
  ImageOff,
  Layers,
  Pin,
  PinOff,
  Route,
  Send,
  SlidersHorizontal,
  Sparkles,
  Trash2,
  Undo2,
  Upload,
  UploadCloud,
  X,
} from "lucide-react";
import {
  DRAW_LAST_PREVIEW_KEY,
  DRAW_SCENE_KEY,
  parseDrawScene,
  drawSceneChanges,
  drawSceneToRestore,
  snapshotDrawScene,
  takePendingDrawScene,
  parseLastPreview,
  planDrawHydration,
  readStored,
  serializeDrawScene,
  serializeLastPreview,
  shouldApplyRestoredPreview,
  shouldPersistLastPreview,
  writeStored,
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
import { apiFetch, getJson, postJson, uploadRawFile } from "../api/client.js";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../approvalState.js";
import { showAlert, showConfirm } from "../appDialog.js";
import { drawEstopContexts, estopTargetArgs } from "../globalEstop.js";
import { usePageEmergencyStop } from "../usePageEstop.js";
import { applyJobPoll, startJobPolling } from "../approvalJobMonitor.js";
import { TERMINAL_STATUSES } from "../state/statusNormalize.js";
import { manualParamsPayload, runExclusive, workbenchResumeSendPrompt } from "../workbenchParams.js";
import { canResumeJob, getResumeStartLine, sendProgressFromResult } from "../estopResumeState.js";
import { applyImagePreset } from "../qualityPresets.js";
import { useEngraveRoute } from "../useEngraveRoute.js";
import {
  MACHINE_FEATURES_EVENT,
  connectedTargetMismatch,
  connectionSummaryView,
  connectionTargetKey,
  describeConnectedTargetKey,
  resolveAirAssistCapability,
  resolveSoftLimitSendWarning,
} from "../deviceConnection.js";
import { useDeviceConnection } from "../useDeviceConnection.js";
import { useLaserMachineCalibration } from "../useLaserMachineCalibration.js";
import { OriginBadge } from "../components/OriginBadge.jsx";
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
import { DrawMaterialCard } from "../components/draw/DrawMaterialCard.jsx";
import { DrawSendCard, isDrawJobActive } from "../components/draw/DrawSendCard.jsx";
import { SendConfirmDialog } from "../components/draw/SendConfirmDialog.jsx";
import { blobToDataUrl, useDrawBoardIO } from "../components/draw/useDrawBoardIO.js";
import { useDrawMaterials } from "../components/draw/useDrawMaterials.js";
import { DrawSelectionAiBar } from "../components/draw/DrawSelectionAiBar.jsx";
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
  DRAW_BACKEND_CONFIG_KEYS,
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

const BACKEND_CONFIG_KEYS = DRAW_BACKEND_CONFIG_KEYS;
const CONFIG_KEYS = BACKEND_CONFIG_KEYS;
const EXCALIDRAW_LANG_CODE = "zh-CN";
// 由 MOSS 主菜单接管打开 / 保存 / 导出 / 清空，避免 Excalidraw 原生菜单绕过图层保存与撤销清空保护
const DRAW_EXCALIDRAW_UI_OPTIONS = {
  canvasActions: {
    loadScene: false,
    saveToActiveFile: false,
    export: false,
    saveAsImage: false,
    clearCanvas: false,
  },
};

export function DrawPage({
  onNavigate,
  active = true,
  connectionStatus = null,
  setConnectionStatus = null,
  onOpenConnection = null,
  activeJobs = [],
  dryRunStatus = null,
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
  // 2026-12-14：全屏纯画布 + 右侧按需滑出双抽屉（工艺与图层 / 刀路与发送），支持图钉固定并排
  const [drawer, setDrawer] = useState({ open: false, tab: "craft" });
  const drawerOpen = drawer.open;
  const drawerTab = drawer.tab;
  const [drawerPinned, setDrawerPinned] = useState(false);
  const drawerPinnedRef = useRef(false);
  drawerPinnedRef.current = drawerPinned;
  const prevExOverlayOpenRef = useRef(false);
  const drawerRef = useRef(null);
  const drawJobUnknown = Boolean((jobStatusUnknown && workflowId) || result?.result?.status === "unknown");
  const prevJobUnknownRef = useRef(false);
  const openDrawer = useCallback((tab) => {
    setDrawer({ open: true, tab });
  }, []);
  useEffect(() => {
    // 轮询失联或任务转入未知态时自动滑出「刀路与发送」，确保“状态未知，请到设备旁确认”告警不被收起抽屉的 inert 隐藏
    if (drawJobUnknown && !prevJobUnknownRef.current) {
      openDrawer("send");
    }
    prevJobUnknownRef.current = drawJobUnknown;
  }, [drawJobUnknown, openDrawer]);
  const setDrawerTab = useCallback((tab) => {
    setDrawer((prev) => (prev.tab === tab ? prev : { ...prev, tab }));
  }, []);
  const closeDrawer = useCallback(({ restoreFocus = false } = {}) => {
    const insideDrawer = Boolean(
      typeof document !== "undefined"
      && drawerRef.current
      && drawerRef.current.contains(document.activeElement),
    );
    setDrawer((prev) => {
      if (!prev.open) return prev;
      if (restoreFocus || insideDrawer) {
        const triggerId = prev.tab === "send" ? "draw-tab-send-btn" : "draw-tab-craft-btn";
        window.requestAnimationFrame(() => document.getElementById(triggerId)?.focus?.());
      }
      return { ...prev, open: false };
    });
  }, []);
  const toggleDrawer = useCallback((tab) => {
    setDrawer((prev) => {
      if (prev.open && prev.tab === tab) {
        return { ...prev, open: false };
      }
      return { open: true, tab };
    });
  }, []);
  useEffect(() => {
    const el = drawerRef.current;
    if (!el) return;
    if (!drawerOpen && el.contains(document.activeElement)) {
      const triggerId = drawerTab === "send" ? "draw-tab-send-btn" : "draw-tab-craft-btn";
      document.getElementById(triggerId)?.focus?.();
    }
    el.inert = !drawerOpen;
  }, [drawerOpen, drawerTab]);
  useEffect(() => {
    // 打开浮动抽屉时若 Excalidraw 右侧原面板（搜索/素材库）仍开着，主动收起它避免双层叠压
    if (!drawerOpen) return;
    const isFloating = !drawerPinned || (typeof window !== "undefined" && window.innerWidth <= 1120);
    if (!isFloating) return;
    const api = excalidrawApiRef.current;
    if (api?.getAppState?.()?.openSidebar) {
      api.updateScene?.({ appState: { openSidebar: null } });
    }
  }, [drawerOpen, drawerPinned]);
  useEffect(() => {
    // 固定并排切换改变了画布宽度，下一帧通知 Excalidraw 重算交互坐标与视口
    if (!active || typeof window === "undefined") return undefined;
    const raf = window.requestAnimationFrame(() => window.dispatchEvent(new Event("resize")));
    return () => window.cancelAnimationFrame(raf);
  }, [active, drawerPinned, drawerOpen]);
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
  const excalidrawApiRef = useRef(null);
  // 两点对位的原画板任务：当前任务本身，或（已换成对位结果时）它指回的原任务
  const registrationSourceRef = useRef("");
  // #23 / #24：保护挂载恢复期，不清空上次预览指针、不被旧响应覆写，并同步到后端应用数据目录
  const previewActionSeqRef = useRef(0);
  // busy 归哪次生成预览所有：对位 / 反馈调参采纳会递增 previewActionSeqRef 丢弃进行中预览的结果，但不能因此让 busy 永远不复位
  const previewBusySeqRef = useRef(0);
  const [lastPreviewHydrated, setLastPreviewHydrated] = useState(false);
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
  const sceneDirtyRef = useRef(false);
  const pendingRemoteSceneRef = useRef(null);
  const dirtyFormKeysRef = useRef(new Set());
  const formHydratedRef = useRef(false);
  const localSessionAcceptedRef = useRef(false);
  const lastPersistedPreviewRef = useRef(undefined);

  const vectorRasterFallback = !hasAssignedLayers && drawMode === "vector" && hasSceneImages;
  const engraveLayerStyle = resolveEngraveLayerVectorStyle(form.vector_style);
  const [aiGenerateOpen, setAiGenerateOpen] = useState(false);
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
    // 恢复时 0.6 秒内排队的旧视图和同步触发的回调都不能写回去。
    pendingSceneRef.current = null;
    applyingRemoteSceneRef.current = true;
    try {
      if (fileEntries.length > 0) api.addFiles?.(fileEntries);
      api.updateScene({ elements: parsed.elements, appState: parsed.appState });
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
    setCanvasElements(parsed.elements || []);
    setSceneRev(appliedSceneRef.current.sceneRev);
    setHasSceneImages(hasSceneImageElements(parsed.elements));
    setStatus(
      parsed.filesDropped
        ? "已恢复上次的画布；插入的图片太大没有存进本机，需要重新插入"
        : "已恢复上次的画布",
    );
    return true;
  }, []);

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
  }, [initialScene]);

  const applyPendingRemoteScene = useCallback((api) => {
    const pending = takePendingDrawScene(pendingRemoteSceneRef.current, {
      apiReady: Boolean(api), canvasReady: canvasReadyRef.current, sceneDirty: sceneDirtyRef.current,
    });
    if (!pending) return false;
    pendingRemoteSceneRef.current = null;
    return applyRemoteSceneToBoard(api, pending);
  }, [applyRemoteSceneToBoard]);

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

      await restoreWorkflow(plan.lastPreviewRaw);
      if (!cancelled) {
        setLastPreviewHydrated(true);
      }
    })();

    return () => {
      cancelled = true;
    };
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
  }, [workflowId, previewSnap, lastPreviewHydrated]);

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

  useEffect(() => {
    formRef.current = form;
  }, [form]);
  useEffect(() => {
    registrationSourceRef.current = result?.result?.registered_from || workflowId || "";
  }, [result, workflowId]);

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
  }, [form]);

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
    let pollState = { id: targetWorkflowId, kind: "workflow", status: awaitingApproval ? "pending" : "sending", progress: null };
    const stop = startJobPolling(
      (signal) => postJson("/api/workflow", { action: "status", workflow_id: targetWorkflowId }, { signal }),
      (res) => {
        if (awaitingApproval) {
          const wf = res?.ok && res?.data?.success ? res.data.result : null;
          if (!wf) {
            if (expiresAt > 0 && Date.now() / 1000 > expiresAt + 5) {
              stop();
              inFlightJobsRef.current.delete(targetWorkflowId);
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
            }
            return;
          }
          awaitingApproval = false;
        }
        pollState = applyJobPoll(pollState, targetWorkflowId, "workflow", res);
        const terminal = TERMINAL_STATUSES.has(pollState.status);
        if (terminal) {
          stop();
          inFlightJobsRef.current.delete(targetWorkflowId);
        }
        // 换预览只切换展示，原作业仍跟踪到终态，供隐藏画板急停。
        if (workflowIdRef.current !== targetWorkflowId) return;
        if (pollState.connectionLost) {
          setJobStatusUnknown(true);
          setStatus("状态未知：无法查询设备，机器可能仍在运行（请到设备旁确认，顶栏急停随时可用）");
          return;
        }
        setJobStatusUnknown(false);
        if (res?.ok && res.data) {
          setResult(res.data);
          const sr = res.data.result?.send_result || {};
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
            const err = res?.data?.result?.send_result?.error || "请检查设备状态";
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
      const inFlight = existing || { jobId: targetId, target: estopTargetArgs(formRef.current) };
      inFlightJobsRef.current.set(targetId, inFlight);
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
        confirmText: "确认重新生成",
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
    const elsewhereKey = connectedTargetMismatch(liveStatus, liveForm);
    if (elsewhereKey) {
      const { modeLabel, targetText } = describeConnectedTargetKey(elsewhereKey);
      const selected = drawTargetReady(liveForm) ? drawTargetLabel(liveForm) : "未填写完整的通道";
      const msg = `当前连着的是${modeLabel} ${targetText}，但所选通道是 ${selected}。请在连接面板切回已连接的通道，或先连接所选通道后再试。`;
      setStatus(msg);
      void showAlert(msg, { title, tone: "warning" });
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
    if (!canSubmitConfirmSend(repeatSend)) {
      setStatus("相同图案再次发送前，请勾选“已移动材料或原点”");
    }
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
    if (!canSubmitConfirmSend(repeatSend)) {
      setStatus("相同图案再次发送前，请勾选“已移动材料或原点”");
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
    const inFlight = { jobId: workflowId, target: estopTargetArgs(form) };
    inFlightJobsRef.current.set(workflowId, inFlight);
    try {
      const res = await postJson("/api/workflow", {
        action: "confirm_send",
        workflow_id: workflowId,
        confirmed: true,
        ...drawConnectionPayload(form),
        offline_sd: Boolean(offlineSd) && !isSerial(form),
        run_in_background: true,
        wait_for_response: true,
      });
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
        setJobStatusUnknown(true);
        setStatus("发送结果未知，正在查询原任务。取消任务与顶栏急停仍可使用。");
        startDrawJobPolling(workflowId, inFlight);
      } else {
        setJobStatusUnknown(false);
        const isMachineMismatch = res.status === 409 && data?.detail?.error_code === "preview_machine_mismatch";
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
          const sendWarnings = Array.isArray(data.result?.send_result?.warnings)
            ? data.result.send_result.warnings.filter((w) => typeof w === "string" && w.trim())
            : [];
          const baseMsg = data.result?.speech || (offlineSd ? "已启动 SD 脱机加工，正在同步进度..." : "已开始雕刻下发，正在同步进度...");
          setStatus(sendWarnings.length > 0 ? `${baseMsg}；⚠️ ${sendWarnings.join("；")}` : baseMsg);
          startDrawJobPolling(workflowId, inFlight);
        } else {
          const msg = (typeof data.result === "string" && data.result) || "发送被拒绝";
          setStatus(msg);
          if (isMachineMismatch) {
            void showAlert(msg, { title: "目标机器不一致 · 请重新生成预览", tone: "warning" });
          }
        }
      }
    } catch (error) {
      setJobStatusUnknown(true);
      setStatus(`发送请求异常（${error.message || error}），状态未知，正在查询原任务；必要时请点取消任务或顶栏急停。`);
      startDrawJobPolling(workflowId, inFlight);
    } finally {
      if (!inFlight.stop) inFlightJobsRef.current.delete(workflowId);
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
    });
    const confirmed = await showConfirm(resumePrompt.message, {
      title: resumePrompt.title,
      tone: "warning",
      danger: resumePrompt.danger,
      confirmText: resumePrompt.confirmText,
      cancelText: "取消",
    });
    if (!confirmed) {
      setStatus("已取消断点续雕确认，机器未启动");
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
    const inFlight = { jobId: workflowId, target: estopTargetArgs(liveForm) };
    inFlightJobsRef.current.set(workflowId, inFlight);
    try {
      const res = await postJson("/api/workflow", {
        action: "resume",
        workflow_id: workflowId,
        confirmed: true,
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
        setJobStatusUnknown(true);
        setStatus("断点续雕请求结果未知，正在查询原任务状态，请勿重复续雕；必要时请点取消任务或顶栏急停。");
        startDrawJobPolling(workflowId, inFlight);
        return;
      }
      setJobStatusUnknown(false);
      setResult(data);
      if (res.ok && data.success) {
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
      setJobStatusUnknown(true);
      setStatus(`断点续雕请求异常（${error.message || error}），状态未知，正在查询原任务；必要时请点取消任务或顶栏急停。`);
      startDrawJobPolling(workflowId, inFlight);
    } finally {
      if (!inFlight.stop) inFlightJobsRef.current.delete(workflowId);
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
    (outcome) => {
      const message = outcome.kind === "sent"
        ? `${outcome.message || "急停 0x18 已发送"}。软件急停不代表物理停机，请到设备旁确认；必要时按实体急停。`
        : `${outcome.message || "急停发送失败"}。请立即使用实体急停，并检查设备连接。`;
      setStatus(message);
      void showAlert(message, { title: outcome.kind === "sent" ? "已发送急停" : "急停未确认", tone: outcome.kind === "sent" ? "warning" : "error" });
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
          <Excalidraw
            excalidrawAPI={setExcalidrawAPI}
            theme="dark"
            langCode={EXCALIDRAW_LANG_CODE}
            UIOptions={DRAW_EXCALIDRAW_UI_OPTIONS}
            renderTopRightUI={renderDrawTopRightUI}
            initialData={initialScene ? {
              elements: initialScene.elements,
              appState: initialScene.appState,
              files: initialScene.files,
            } : undefined}
            onChange={(elements, appState, files) => {
              if (applyingRemoteSceneRef.current) return;
              const prunedLayers = pruneDeletedLayerElements(layersStateRef.current, elements);
              if (prunedLayers !== layersStateRef.current) {
                layersStateRef.current = prunedLayers;
                setLayersState(prunedLayers);
              }
              const next = snapshotDrawScene(elements, appState, files, prunedLayers);
              // Excalidraw 先给 API，initialData 恢复后才发第一次 onChange。
              if (!canvasReadyRef.current) {
                canvasReadyRef.current = true;
                appliedSceneRef.current = next;
                setCanvasElements(elements);
                if (applyPendingRemoteScene(excalidrawApiRef.current)) return;
              }
              if (pendingRemoteSceneRef.current) return;
              const changes = drawSceneChanges(appliedSceneRef.current, next);
              appliedSceneRef.current = next;
              if (changes.content) {
                sceneDirtyRef.current = true;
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
              // Excalidraw 自带右侧栏（搜索/素材库）或帮助弹窗打开时自动收起浮动 MOSS 抽屉，避免被画布层叠上下文压住
              const exOverlayOpen = Boolean(appState?.openSidebar || appState?.openDialog);
              if (exOverlayOpen && !prevExOverlayOpenRef.current) {
                const isFloating = !drawerPinnedRef.current || (typeof window !== "undefined" && window.innerWidth <= 1120);
                if (isFloating) {
                  setDrawer((prev) => (prev.open ? { ...prev, open: false } : prev));
                }
              }
              prevExOverlayOpenRef.current = exOverlayOpen;
            }}
          >
            <MainMenu>
              <MainMenu.Group title="导入到画布">
                <MainMenu.Item
                  id="draw-import-svg"
                  icon={<Upload size={14} aria-hidden="true" />}
                  disabled={busy || !excalidrawAPI}
                  onSelect={() => importSvgInputRef.current?.click()}
                >
                  导入 SVG / DXF
                </MainMenu.Item>
                <MainMenu.Item
                  id="draw-import-scene"
                  icon={<Upload size={14} aria-hidden="true" />}
                  disabled={busy || !excalidrawAPI}
                  onSelect={() => importInputRef.current?.click()}
                >
                  导入场景 (.excalidraw)
                </MainMenu.Item>
              </MainMenu.Group>
              <MainMenu.Separator />
              <MainMenu.Group title="保存与导出">
                <MainMenu.Item
                  id="draw-save-scene"
                  icon={<FileJson size={14} aria-hidden="true" />}
                  disabled={busy || !excalidrawAPI}
                  onSelect={downloadScene}
                >
                  保存场景（含图层）
                </MainMenu.Item>
                <MainMenu.Item
                  id="draw-export-png"
                  icon={<Download size={14} aria-hidden="true" />}
                  disabled={busy || !excalidrawAPI}
                  onSelect={downloadPng}
                >
                  导出 PNG 图片
                </MainMenu.Item>
              </MainMenu.Group>
              <MainMenu.Separator />
              <MainMenu.Group title="画布清理">
                {hasReferenceBackdrop ? (
                  <MainMenu.Item
                    id="draw-clear-reference"
                    icon={<ImageOff size={14} aria-hidden="true" />}
                    disabled={busy || !excalidrawAPI}
                    onSelect={clearReferenceElements}
                  >
                    移除参考底图
                  </MainMenu.Item>
                ) : null}
                {canUndoClear ? (
                  <MainMenu.Item
                    id="draw-undo-clear"
                    icon={<Undo2 size={14} aria-hidden="true" />}
                    disabled={busy || !excalidrawAPI}
                    onSelect={undoClearCanvas}
                  >
                    撤销清空
                  </MainMenu.Item>
                ) : (
                  <MainMenu.Item
                    id="draw-clear-canvas"
                    icon={<Trash2 size={14} aria-hidden="true" />}
                    disabled={busy || !excalidrawAPI}
                    onSelect={clearCanvas}
                  >
                    清空画布
                  </MainMenu.Item>
                )}
              </MainMenu.Group>
              <MainMenu.Separator />
              <MainMenu.DefaultItems.SearchMenu />
              <MainMenu.DefaultItems.ChangeCanvasBackground />
              <MainMenu.DefaultItems.Help />
            </MainMenu>
          </Excalidraw>

          {/* 左上紧邻 Excalidraw ☰ 菜单：只留「AI 生图」；清空或垫参考底图后临时浮出快捷恢复/移除 */}
          <div className="draw-floating-top-left" role="toolbar" aria-label="创作画板快捷入口">
            <button
              type="button"
              id="draw-ai-generate-btn"
              className="btn draw-ai-entry-btn"
              onClick={() => setAiGenerateOpen(true)}
              disabled={busy || !excalidrawAPI}
              title="用 AI 按描述生成线稿、剪影、印章等图案，按工艺放进对应图层"
            >
              <Sparkles size={14} aria-hidden="true" />
              <span>AI 生图</span>
            </button>
            {canUndoClear ? (
              <button
                type="button"
                id="draw-undo-clear-chip"
                className="btn btn-ghost draw-clear-btn draw-floating-chip"
                onClick={undoClearCanvas}
                disabled={busy || !excalidrawAPI}
                title="恢复刚才清空的全部图形与图层"
              >
                <Undo2 size={13} aria-hidden="true" />
                <span>撤销清空</span>
              </button>
            ) : null}
            {hasReferenceBackdrop ? (
              <button
                type="button"
                id="draw-clear-reference-chip"
                className="btn btn-ghost draw-floating-chip"
                onClick={clearReferenceElements}
                disabled={busy || !excalidrawAPI}
                title="移除从摄像头垫入的摆位参考底图"
              >
                <ImageOff size={13} aria-hidden="true" />
                <span>移除底图</span>
              </button>
            ) : null}
          </div>

          {/* 顶部非阻塞状态提示（pointer-events: none，不拦截画布绘拖操作） */}
          <div className="draw-status-stack" aria-live="polite">
            {status ? (
              <span className="draw-note draw-status-pill" title={status} role="status">{status}</span>
            ) : null}
            {drawSyncWarning ? (
              <span className="draw-note draw-status-pill is-warn" role="alert">{drawSyncWarning}</span>
            ) : null}
          </div>

          {/* 底部唯一悬浮药丸：平时极简操作，选中图形原地变形为微调与归层，避开 Excalidraw 左下缩放/撤销 */}
          <div className="draw-bottom-dock-wrap">
            <div
              className={`draw-board-action-bar${hasSelection ? " is-selection" : ""}`}
              id="draw-board-action-bar"
              role="toolbar"
              aria-label="画布底部快捷操作"
            >
              {hasSelection ? (
                <DrawSelectionAiBar
                  selection={selectionAi.selection}
                  working={selectionAi.working}
                  canUndo={selectionAi.canUndo}
                  undoLabel={selectionAi.undoLabel}
                  onAction={(action) => void selectionAi.runAction(action)}
                  onInstruction={(text) => void selectionAi.runInstruction(text)}
                  onUndo={selectionAi.undoLast}
                  layerAssignButtons={layerAssignButtons}
                  selectedLayerKind={selectedLayerKind}
                  onAssignLayer={handleAssignLayer}
                  onUnassignSelected={handleUnassignSelected}
                  onPreview={generatePreview}
                  previewDisabled={busy || !excalidrawAPI}
                  previewBusy={busy}
                  hasWorkflow={Boolean(workflowId)}
                  onClearSelection={handleClearSelection}
                />
              ) : (
                <>
                  <button
                    type="button"
                    id="draw-dock-material"
                    className="btn btn-ghost draw-dock-chip"
                    onClick={() => openDrawer("craft")}
                    title="滑出「工艺与图层」抽屉调整材料、尺寸与图层"
                  >
                    <Layers size={14} aria-hidden="true" />
                    <span>{dockMaterialText}</span>
                  </button>
                  <button
                    type="button"
                    id="draw-dock-connection"
                    className="btn btn-ghost draw-dock-chip"
                    onClick={onOpenConnection}
                    title="点击打开统一设备连接面板"
                  >
                    <span className={`conn-summary-dot is-${dockConn.statusTone}`} aria-hidden="true" />
                    <span>{dockConn.modeLabel} · {dockConn.targetText} · {dockConn.statusText}</span>
                  </button>
                  <span
                    className="draw-dock-origin"
                    id="draw-dock-origin"
                    title={drawOriginNote(result?.result)}
                  >
                    <OriginBadge origin={result?.result?.registration ? "point2" : "lower_left"} />
                    <span>{result?.result?.registration ? "第 2 标记起点" : "左下角起点"}</span>
                  </span>
                  {canActOnWorkflow ? (
                    <button
                      type="button"
                      id="draw-dock-preview-summary"
                      className={`btn btn-ghost draw-dock-chip draw-dock-summary${previewStale ? " is-stale" : ""}`}
                      onClick={() => openDrawer("send")}
                      title={`${drawOriginNote(result?.result)}；点击滑出「刀路与发送」抽屉`}
                    >
                      <span>{dockSummaryText}</span>
                    </button>
                  ) : null}
                  {selectionAi.canUndo ? (
                    <button
                      type="button"
                      id="draw-ai-bar-undo"
                      className="btn btn-ghost draw-dock-chip"
                      disabled={Boolean(selectionAi.working)}
                      onClick={selectionAi.undoLast}
                      title="撤回刚才这一次修改；之后又改了画布就不能用这个按钮撤回了"
                    >
                      <Undo2 size={13} aria-hidden="true" />
                      <span>撤回本次修改{selectionAi.undoLabel ? `（${selectionAi.undoLabel}）` : ""}</span>
                    </button>
                  ) : null}
                  <span className="draw-dock-sep" aria-hidden="true" />
                  <button
                    type="button"
                    id="draw-dock-preview-btn"
                    className="primary-button draw-dock-btn"
                    onClick={generatePreview}
                    disabled={busy || !excalidrawAPI}
                  >
                    <UploadCloud size={15} aria-hidden="true" />
                    <span>{busy ? "正在解算..." : workflowId ? "重新生成预览" : "生成预览"}</span>
                  </button>
                  {canActOnWorkflow && !previewStale && Boolean(jobSummary?.actual_width_mm) ? (
                    <button
                      type="button"
                      id="draw-dock-framing-btn"
                      className="btn btn-ghost draw-dock-btn"
                      onClick={() => {
                        if (!hostReady && onOpenConnection) {
                          onOpenConnection();
                        } else {
                          void runFraming();
                        }
                      }}
                      disabled={busy || externalBusy || (!hostReady && !onOpenConnection)}
                      title={
                        externalBusy
                          ? externalReason
                          : hostReady
                            ? "激光头沿作品外框绕一圈核对位置（不出光）"
                            : `${drawTargetMissingText(form)}（点击配置连接）`
                      }
                    >
                      <Eye size={14} aria-hidden="true" />
                      <span>先走边框</span>
                    </button>
                  ) : null}
                  <button
                    type="button"
                    id="draw-dock-send-btn"
                    className={dockNeedsConn ? "btn btn-ghost draw-dock-btn" : "btn btn-hud-fire draw-dock-btn"}
                    onClick={() => {
                      if (dockNeedsConn) {
                        if (onOpenConnection) onOpenConnection();
                        else openSendConfirmation();
                      } else {
                        openSendConfirmation();
                      }
                    }}
                    disabled={busy || externalBusy || (!canConfirmSend && !dockNeedsConn)}
                    title={
                      externalBusy
                        ? externalReason
                        : !canActOnWorkflow
                          ? "请先点击「生成预览」"
                          : previewStale
                            ? "画布或参数已修改，请先重新生成预览"
                            : dockNeedsConn
                              ? `${drawTargetMissingText(form)}（点击打开设备连接面板）`
                              : !summaryAllowsSend
                                ? "当前不可发送：请检查材料厚度参数与确认权限"
                                : undefined
                    }
                  >
                    <Send size={15} aria-hidden="true" />
                    <span>
                      {externalBusy
                        ? "激光机运行中"
                        : previewStale
                          ? "参数已改 · 请先重算"
                          : dockNeedsConn
                            ? "请先配置连接"
                            : "确认发送"}
                    </span>
                  </button>
                </>
              )}
            </div>
          </div>
        </div>

        {/* 右侧按需滑出双抽屉（常驻挂载保持表单与折叠态，收起时不占画布宽度并置 inert 防焦点滞留） */}
        <aside
          ref={drawerRef}
          className={`draw-drawer${drawerOpen ? " is-open" : ""}${drawerPinned ? " is-pinned" : ""}`}
          id="draw-drawer"
          aria-label="创作画板配置与刀路抽屉"
          aria-hidden={!drawerOpen}
          onKeyDown={(event) => {
            if (event.key !== "Escape") return;
            if (event.defaultPrevented || event.nativeEvent?.isComposing || event.keyCode === 229) return;
            if (document.querySelector(".ob-select-popover, .mat-modal-backdrop, .modal-backdrop, .send-overlay.show")) return;
            event.stopPropagation();
            closeDrawer({ restoreFocus: true });
          }}
        >
          <div className="draw-drawer-head">
            <div className="draw-drawer-tabs" role="tablist" aria-label="画板抽屉页签">
              <button
                type="button"
                role="tab"
                id="draw-drawer-tab-craft"
                aria-selected={drawerTab === "craft"}
                className={`draw-drawer-tab${drawerTab === "craft" ? " is-active" : ""}`}
                onClick={() => setDrawerTab("craft")}
              >
                工艺与图层
              </button>
              <button
                type="button"
                role="tab"
                id="draw-drawer-tab-send"
                aria-selected={drawerTab === "send"}
                className={`draw-drawer-tab${drawerTab === "send" ? " is-active" : ""}`}
                onClick={() => setDrawerTab("send")}
              >
                刀路与发送
              </button>
            </div>
            <button
              type="button"
              id="draw-drawer-pin"
              className={`btn btn-ghost draw-drawer-icon-btn${drawerPinned ? " is-active" : ""}`}
              aria-pressed={drawerPinned}
              onClick={() => setDrawerPinned((p) => !p)}
              title={drawerPinned ? "取消固定并排，切回悬浮覆盖" : "固定并排显示，不遮挡画布右侧"}
              aria-label={drawerPinned ? "取消固定抽屉" : "固定抽屉并排"}
            >
              {drawerPinned ? <PinOff size={14} aria-hidden="true" /> : <Pin size={14} aria-hidden="true" />}
            </button>
            <button
              type="button"
              id="draw-drawer-close"
              className="btn btn-ghost draw-drawer-icon-btn"
              onClick={() => closeDrawer({ restoreFocus: true })}
              title="收起抽屉"
              aria-label="收起抽屉"
            >
              <X size={15} aria-hidden="true" />
            </button>
          </div>

          <div className="draw-drawer-pane-host" hidden={drawerTab !== "craft"}>
            <DrawMaterialCard
              form={form}
              updateForm={updateForm}
              drawMode={drawMode}
              engraveRoute={engraveRoute}
              setEngraveRoute={setEngraveRoute}
              engraveRouteSaving={engraveRouteSaving}
              engraveRouteReadOnly={engraveRouteReadOnly}
              applyImageQualityPreset={(key) => {
                const next = applyImagePreset(key);
                if (!next) return;
                dirtyFormKeysRef.current.add("image_mode");
                dirtyFormKeysRef.current.add("line_interval_scale");
                setForm((current) => ({ ...current, image_mode: next.imageMode, line_interval_scale: next.intervalScale }));
              }}
              materialLibrary={materialLibrary}
              materialMode={materialMode}
              materialSelectValue={materialSelectValue}
              handleMaterialSelectChange={handleMaterialSelectChange}
              handleThicknessSelectChange={handleThicknessSelectChange}
              handleReturnToLibrary={handleReturnToLibrary}
              materialRefreshBusy={materialRefreshBusy}
              refreshMaterialLibrary={refreshMaterialLibrary}
              selectedOnly={selectedOnly}
              setSelectedOnly={setSelectedOnly}
              selectionKey={selectionKey}
              hasSceneImages={hasSceneImages}
              fillSettings={fillSettings}
              updateFillSettings={updateFillSettings}
              materialApplied={materialApplied}
              materialLayer={materialLayer}
              saveFillToMaterial={saveFillToMaterial}
              hasRec={hasRec}
              recPowerPct={recPowerPct}
              recFeedMpm={recFeedMpm}
              recPasses={recPasses}
              recParamSource={recParamSource}
              customParams={customParams}
              setCustomParams={setCustomParams}
              customPower={customPower}
              setCustomPower={setCustomPower}
              customFeed={customFeed}
              setCustomFeed={setCustomFeed}
              customPasses={customPasses}
              setCustomPasses={setCustomPasses}
              maxWidthMm={maxWidthMm}
              maxHeightMm={maxHeightMm}
              workspaceLimits={effectiveWorkspaceLimits}
              onResetManualLimits={canEditProfiles ? handleResetManualLimits : null}
              layersPanelOpen={layersPanelOpen}
              onToggleLayersPanel={setLayersPanelOpen}
              layersState={layersState}
              layersMembership={layersMembership}
              layerAssignButtons={layerAssignButtons}
              layerRecs={layerRecs}
              airCapability={airCapability}
              onAssignLayer={handleAssignLayer}
              onUnassignSelected={handleUnassignSelected}
              onClearLayer={(kind) => {
                const nextLayers = clearDrawLayerElements(layersStateRef.current, kind);
                persistLayersWithScene(nextLayers);
                const labelMap = { image: "图片雕刻", engrave: "矢量雕刻", cut: "切割" };
                setStatus(`已清空「${labelMap[kind] || kind}」图层`);
              }}
              onUpdateLayerParam={(kind, patch) => {
                const prev = layersStateRef.current;
                const nextLayers = {
                  ...prev,
                  [kind]: {
                    ...prev[kind],
                    ...patch,
                  },
                };
                persistLayersWithScene(nextLayers);
              }}
              onResetLayerParams={(kind) => {
                const nextLayers = resetDrawLayerParams(layersStateRef.current, kind);
                persistLayersWithScene(nextLayers);
                const labelMap = { image: "图片雕刻", engrave: "矢量雕刻", cut: "切割" };
                setStatus(`已恢复「${labelMap[kind] || kind}」图层推荐参数`);
              }}
            />
          </div>

          <div className="draw-drawer-pane-host" hidden={drawerTab !== "send"}>
            <DrawSendCard
              form={form}
              busy={busy}
              framingBusy={framingBusy}
              excalidrawAPI={excalidrawAPI}
              workflowId={workflowId}
              result={result}
              web={web}
              jobSummary={jobSummary}
              previewStale={previewStale}
              hostReady={hostReady}
              canActOnWorkflow={canActOnWorkflow}
              canConfirmSend={canConfirmSend}
              summaryAllowsSend={summaryAllowsSend}
              framingShape={framingShape}
              setFramingShape={handleFramingShapeChange}
              framingShapeReadOnly={!canEditProfiles}
              motionPayload={motionPayload}
              workArea={{ width_mm: maxWidthMm, height_mm: maxHeightMm }}
              setStatus={setStatus}
              generatePreview={generatePreview}
              openSendConfirmation={openSendConfirmation}
              resumeWorkflow={resumeWorkflow}
              runFraming={runFraming}
              cancelWorkflow={cancelWorkflow}
              adoptRegistered={adoptRegistered}
              adoptFeedbackWorkflow={adoptFeedbackWorkflow}
              downloadFromUrl={downloadFromUrl}
              jobStatusUnknown={jobStatusUnknown}
              activeJobs={activeJobs}
              framingNote={canActOnWorkflow && !previewStale ? framingNote : ""}
              connectionStatus={connectionStatus}
              dryRunEnabled={dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined}
            />
          </div>
        </aside>
      </section>

      <AiGenerateModal
        open={aiGenerateOpen}
        onClose={() => setAiGenerateOpen(false)}
        workArea={{ width_mm: maxWidthMm, height_mm: maxHeightMm }}
        rasterPxPerMm={effectiveDrawAiRasterPxPerMm({
          pixelSizeMm: (layersPanelOpen || hasAssignedLayers || aiGenerateOpen)
            ? (layerRecs?.image?.pixelSizeMm ?? recPixelSizeMm)
            : recPixelSizeMm,
          lineIntervalScale: form.line_interval_scale,
        })}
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
          requireMovedAck={requiresMovedMaterialAcknowledgement(repeatSend)}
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
