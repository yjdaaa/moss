import React, { useState, useEffect, useRef, useCallback } from "react";
import {
  Type,
  FileCode,
  Image as ImageIcon,
  PenTool,
  ArrowUpRight,
} from "lucide-react";
import { postJson } from "../api/client.js";
import { MaterialModal } from "../components/MaterialModal.jsx";
import { ConsoleDrawer } from "../components/ConsoleDrawer.jsx";
import { FeedbackPanel } from "../components/FeedbackPanel.jsx";
import { approvalPendingMessage, isApprovalRequiredResponse } from "../approvalState.js";
import {
  buildConfirmSendPayload,
  connectedChannelMismatchReason,
  parseConfirmSendError,
} from "../confirmSend.js";
import { TERMINAL_STATUSES } from "../state/statusNormalize.js";
import {
  DEFAULT_IMAGE_EXTRAS,
  checkDerivedWorkbenchAdoption,
  imageModeFields,
  imageParamsPayload,
  isWorkbenchPreviewStale,
  manualParamsPayload,
  readControllerOverride,
  recordControllerOverride,
  resolveTextStyle,
  textBorderCutAllowed,
  runExclusive,
  workbenchConfirmSendPrompt,
  workbenchFeedbackInputs,
  workbenchInputSignature,
  sendProgressForUnknownResult,
  workbenchCanonicalTarget,
  workbenchConnectionFields,
  workbenchResumeSendPrompt,
  normalizeWorkbenchText,
  recentTaskLabel,
  textBorderPayload,
  workbenchTextPayload,
} from "../workbenchParams.js";
import { framingRequest, framingShapeText } from "../aiPreviewState.js";
import { drawConnectionPayload, drawTargetLabel, drawTargetReady, machineParamSignature } from "../drawConnection.js";
import { exportFile } from "../saveFile.js";
import { showAlert, showConfirm, showEstopResult } from "../appDialog.js";
import { estopTargetArgs, estopTargetFromDescription, visibleEstopContext, withConnectedEstopTarget } from "../globalEstop.js";
import { settleInFlight, trackInFlight } from "../app/inFlightTargets.js";
import { usePageEmergencyStop } from "../usePageEstop.js";
import { estopPressCount } from "../estopBus.js";
import { applyJobPoll, startJobPolling } from "../approvalJobMonitor.js";
import { canResumeJob, getResumeStartLine, sendProgressFromResult } from "../estopResumeState.js";
import { FoldHeader } from "../components/FoldHeader.jsx";
import { applyImagePreset } from "../qualityPresets.js";
import { useEngraveRoute } from "../useEngraveRoute.js";
import { useTextOrigin } from "../useTextOrigin.js";
import {
  fillSettingsPayload,
  fillSettingsSignature,
  normalizeFillSettings,
  rasterScanPayload,
  rasterScanSignature,
  writeMachineMotion,
} from "../fillOptions.js";
import { WbCard, WorkbenchCanvas } from "../components/WorkbenchCanvas.jsx";
import { WorkbenchLinkCard } from "../components/workbench/WorkbenchLinkCard.jsx";
import { WorkbenchTextTool } from "../components/workbench/WorkbenchTextTool.jsx";
import { WorkbenchRecentTasks } from "../components/workbench/WorkbenchRecentTasks.jsx";
import { WorkbenchImageTool } from "../components/workbench/WorkbenchImageTool.jsx";
import { WorkbenchGcodeTool } from "../components/workbench/WorkbenchGcodeTool.jsx";
import { WorkbenchMaterialCard } from "../components/workbench/WorkbenchMaterialCard.jsx";
import { WorkbenchMonitorCard } from "../components/workbench/WorkbenchMonitorCard.jsx";
import { loadWorkbenchPreviewUrl, useWorkbenchAssets } from "../components/workbench/useWorkbenchAssets.js";
import { normalizeNumericThickness, pickThicknessForMaterial } from "../materialSelectState.js";
import {
  DEVICE_LOG_EVENT,
  connectionTargetKey,
  disconnectControllerConnection,
  formatNetworkTargetHost,
  normalizeSerialPort,
  probeControllerConnection,
  readBufferedDeviceLogs,
  resolveSoftLimitSendWarning,
  syncHardwareMachineFeatures,
  syncHardwareWorkspaceLimits,
} from "../deviceConnection.js";
import {
  applyAuthoritativeMachineProfilesSnapshot,
  clearTargetMachineProfile,
} from "../machineProfileSync.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import { useDeviceConnection } from "../useDeviceConnection.js";
import { useLaserMachineCalibration } from "../useLaserMachineCalibration.js";

export { loadWorkbenchPreviewUrl };

function readLocal(key, fallback) {
  try {
    const val = globalThis.localStorage?.getItem(key);
    return val ?? fallback;
  } catch {
    return fallback;
  }
}

function writeLocal(key, value) {
  try {
    globalThis.localStorage?.setItem(key, String(value));
  } catch {
    // 存储受限时仅在当前会话生效
  }
}

export function HomePage({
  onNavigate,
  connectionStatus,
  setConnectionStatus,
  onOpenConnection = null,
  mcpStatus: externalMcpStatus = null,
  voiceStatus = null,
  onOpenVoice = null,
  activeJobs = [],
  dryRunStatus = null,
}) {
  // Connection state（连接参数读写收口在 useDeviceConnection，全站共用同一份存储）
  const {
    connectionMode,
    serialPort,
    baudrate,
    networkHost,
    setNetworkHost,
    telnetPort,
  } = useDeviceConnection({ numeric: true });
  const deviceConnection = { connectionMode, serialPort, baudrate, networkHost, telnetPort };

  // Active Tool Mode
  const [activeTool, setActiveTool] = useState("text"); // text, image, gcode

  // Tool specific inputs（图片与已有 G-code 独立存放，互不串文件）
  const [textContent, setTextContent] = useState(
    () => normalizeWorkbenchText(readLocal("laser-forge-text", "MOSS")) || "MOSS"
  );
  // 外框 / 铭牌（2026-11-26）：形状、双线与木牌尺寸，按本机记住
  const [textBorder, setTextBorder] = useState(() => {
    try {
      const saved = JSON.parse(readLocal("laser-forge-text-border", "null"));
      if (saved && typeof saved === "object") {
        return {
          shape: String(saved.shape || "none"),
          double: Boolean(saved.double),
          boardWidthMm: String(saved.boardWidthMm ?? ""),
          boardHeightMm: String(saved.boardHeightMm ?? ""),
        };
      }
    } catch {
      // 记录损坏时回到无外框
    }
    return { shape: "none", double: false, boardWidthMm: "", boardHeightMm: "" };
  });
  const [fontSizeMm, setFontSizeMm] = useState(() => {
    const saved = Number(readLocal("laser-forge-font-size", "12"));
    return Number.isFinite(saved) && saved >= 1 && saved <= 100 ? saved : 12;
  });
  const [textStyle, setTextStyle] = useState(
    () => resolveTextStyle(readLocal("laser-forge-text-style", "outline")).style
  );
  // 对刀起点（r48）：后端全局设置，工作台与语音共用；手机连电脑时只改本次
  const { origin: textOrigin, setOrigin: setTextOrigin, readOnly: textOriginReadOnly } = useTextOrigin();
  const sendInFlightRef = useRef(false);
  const exportInFlightRef = useRef(false);
  const currentConnectionTarget = {
    connection_mode: connectionMode,
    port: serialPort,
    baudrate: String(baudrate),
    network_host: networkHost,
    network_telnet_port: String(telnetPort),
  };
  const currentConnectionTargetRef = useRef(currentConnectionTarget);
  currentConnectionTargetRef.current = currentConnectionTarget;
  const {
    fillSettings,
    setFillSettings,
    updateFillSettings,
    materialLayer,
    materialApplied,
    applyRecommendationLayer,
    clearRecommendationLayer,
    saveLayerOptionsToMaterial,
    maxWidthMm,
    maxHeightMm,
    canEditProfiles,
    motionPayload,
    framingShape,
    handleFramingShapeChange,
  } = useLaserMachineCalibration(currentConnectionTarget);
  const pendingRecallFillPatchRef = useRef(null);
  const applyRecommendationWithRecall = useCallback((rec) => {
    applyRecommendationLayer(rec);
    const patch = pendingRecallFillPatchRef.current;
    if (patch) {
      pendingRecallFillPatchRef.current = null;
      setFillSettings((prev) => normalizeFillSettings({ ...prev, ...patch }));
    }
  }, [applyRecommendationLayer, setFillSettings]);
  const clearRecommendationWithRecall = useCallback(() => {
    clearRecommendationLayer();
    const patch = pendingRecallFillPatchRef.current;
    if (patch) {
      pendingRecallFillPatchRef.current = null;
      setFillSettings((prev) => normalizeFillSettings({ ...prev, ...patch }));
    }
  }, [clearRecommendationLayer, setFillSettings]);
  const handleFillSettingsChange = useCallback((next) => {
    pendingRecallFillPatchRef.current = null;
    updateFillSettings(next);
  }, [updateFillSettings]);

  const [selectedMaterial, setSelectedMaterial] = useState(
    () => readLocal("laser-forge-mat", "椴木") || "椴木"
  );
  const [selectedThickness, setSelectedThickness] = useState(
    () => normalizeNumericThickness(readLocal("laser-forge-thick", "3"), "3")
  );
  const [imageEngravingMode, setImageEngravingMode] = useState("raster");
  const {
    route: engraveRoute,
    setRoute: setEngraveRoute,
    saving: engraveRouteSaving,
    readOnly: engraveRouteReadOnly,
  } = useEngraveRoute();

  // Logs & Telemetry（正序追加：从上往下滚动，最新日志位于最底部；同步接收全局设备连接弹窗与启动握手日志）
  const [logs, setLogs] = useState(() => readBufferedDeviceLogs());
  useEffect(() => {
    const onDeviceLog = (e) => {
      const entry = e?.detail;
      if (!entry) return;
      setLogs((prev) => [...prev.slice(-99), entry]);
    };
    window.addEventListener(DEVICE_LOG_EVENT, onDeviceLog);
    return () => window.removeEventListener(DEVICE_LOG_EVENT, onDeviceLog);
  }, []);
  const addLog = useCallback((tag, message, level = "info") => {
    const time = new Date().toLocaleTimeString();
    setLogs((prev) => [...prev.slice(-99), { time, tag, message, level }]);
  }, []);

  const {
    materials,
    availableThicknesses,
    surfaceOnlyMaterial,
    textStyleEffective,
    powerPercent,
    recommendedFeedRate,
    recommendedPasses,
    recommendedPixelSizeMm,
    hasRecommendation,
    paramSource,
    recommendedMidtoneGamma,
    connectedMachine,
    bumpRecRefresh,
    loadMaterials,
    mcpStatus,
    previewUrl,
    gcodeText,
    gcodeLineCount,
    gcodeLoading,
    ensureGcodeText,
    timeEstimate,
    dimensions,
    fitNote,
    fillNote,
    routeNote,
    hydrateGeneratedWorkflowAssets,
    hydrateDerivedWorkflowAssets,
  } = useWorkbenchAssets({
    selectedMaterial,
    setSelectedMaterial,
    selectedThickness,
    setSelectedThickness,
    activeTool,
    textStyle,
    engraveRoute,
    imageEngravingMode,
    networkHost,
    setNetworkHost,
    connectionForm: currentConnectionTarget,
    connectionStatus,
    externalMcpStatus,
    applyRecommendationLayer: applyRecommendationWithRecall,
    clearRecommendationLayer: clearRecommendationWithRecall,
    addLog,
  });

  const textUsesFill = resolveTextStyle(textStyleEffective).textFill !== "outline";
  const textIsCut = resolveTextStyle(textStyleEffective).laserMode === "cut";
  // N3：“切下外框”勾选框隐藏（切割刻法或表面通用材质）时，签名与提交同步屏蔽 cutBorder / border_cut
  const canCutBorder = textBorderCutAllowed({ textIsCut, surfaceOnly: surfaceOnlyMaterial });
  const effectiveTextBorder = textBorder?.cutBorder && !canCutBorder
    ? { ...textBorder, cutBorder: false }
    : textBorder;

  const [controllerOverride, setControllerOverride] = useState(() => readControllerOverride(currentConnectionTarget));
  useEffect(() => {
    setControllerOverride(readControllerOverride({
      connection_mode: connectionMode,
      port: serialPort,
      baudrate: String(baudrate),
      network_host: networkHost,
      network_telnet_port: String(telnetPort),
    }));
  }, [connectionMode, serialPort, baudrate, networkHost, telnetPort]);
  useEffect(() => {
    if (!Array.isArray(activeJobs) || activeJobs.length === 0) return;
    const target = {
      connection_mode: connectionMode,
      port: serialPort,
      baudrate: String(baudrate),
      network_host: networkHost,
      network_telnet_port: String(telnetPort),
    };
    let updated = false;
    for (const job of activeJobs) {
      if (job?.last_status_report && recordControllerOverride(job.target || target, job.last_status_report)) {
        updated = true;
      }
    }
    if (updated) {
      setControllerOverride(readControllerOverride(target));
    }
  }, [activeJobs, connectionMode, serialPort, baudrate, networkHost, telnetPort]);

  // 图片 / G-code 上传的序号与存活标志归状态拥有者：切换工具标签卸载上传组件时，已发出的上传返回后仍写回这里，
  // 回到标签能看到、不用重传；离开工作台（本页卸载）才丢弃。移除、换文件、回填最近任务都递增序号作废迟到结果
  const imageUploadSeqRef = useRef(0);
  const gcodeUploadSeqRef = useRef(0);
  const workbenchMountedRef = useRef(true);
  useEffect(() => {
    workbenchMountedRef.current = true;
    return () => {
      workbenchMountedRef.current = false;
    };
  }, []);
  const [uploadedImagePath, setUploadedImagePath] = useState("");
  const [uploadedImageName, setUploadedImageName] = useState("");
  const [uploadedImageThumb, setUploadedImageThumb] = useState("");
  // 由状态拥有者 HomePage 统一负责本地 blob: 缩略图 URL 回收：切换工具标签卸载 WorkbenchImageTool
  // 时不提前 revoke，更换图片、清空或离开工作台时自动释放。
  useEffect(() => {
    const url = uploadedImageThumb;
    return () => {
      if (
        typeof url === "string"
        && url.startsWith("blob:")
        && typeof URL !== "undefined"
        && typeof URL.revokeObjectURL === "function"
      ) {
        URL.revokeObjectURL(url);
      }
    };
  }, [uploadedImageThumb]);
  const [imageWidthMm, setImageWidthMm] = useState("");
  const [imageHeightMm, setImageHeightMm] = useState("");
  const [imageMode, setImageMode] = useState("auto");
  const [imageExtras, setImageExtras] = useState(DEFAULT_IMAGE_EXTRAS);
  const [midtoneTouched, setMidtoneTouched] = useState(false);
  const setImageExtra = (key, value) => setImageExtras((prev) => ({ ...prev, [key]: value }));
  const handleChangeMidtone = (value) => {
    setImageExtras((prev) => ({ ...prev, midtoneGamma: String(value) }));
    setMidtoneTouched(true);
  };
  const handleResetMidtone = () => {
    setImageExtras((prev) => ({ ...prev, midtoneGamma: "" }));
    setMidtoneTouched(false);
  };
  const imageFields = imageModeFields(imageMode);
  const applyImageQualityPreset = (key) => {
    const next = applyImagePreset(key);
    if (!next) return;
    setImageMode(next.imageMode);
    setImageExtra("intervalScale", next.intervalScale);
  };

  const [uploadedGcodePath, setUploadedGcodePath] = useState("");
  const [uploadedGcodeName, setUploadedGcodeName] = useState("");

  // n73：这次自定义功率 / 速度 / 遍数（只影响这次生成的刀路，不写回材料库）
  const [customParams, setCustomParams] = useState(false);
  const [customPower, setCustomPower] = useState("50");
  const [customFeed, setCustomFeed] = useState("1200");
  const [customPasses, setCustomPasses] = useState("1");

  // Workflow / Output / Preview state
  const [currentWorkflow, setCurrentWorkflow] = useState(null);
  const [previewSignature, setPreviewSignature] = useState("");
  const [lastSentSha256, setLastSentSha256] = useState(
    () => readLocal("laser-forge-last-sent-sha256", "") || ""
  );
  const [busy, setBusy] = useState(false);
  const [framingBusy, setFramingBusy] = useState(false);

  const currentConnectionKey =
    connectionMode === "serial"
      ? `serial:${normalizeSerialPort(serialPort)}:${baudrate}`
      : `network:${formatNetworkTargetHost(networkHost)}:${telnetPort}`;

  const signatureInputs = {
    activeTool,
    textContent,
    textBorder: effectiveTextBorder,
    fontSizeMm,
    textStyle: textStyleEffective,
    textOrigin,
    engraveRoute,
    // 自动过扫描随机器加速度变，读到新的加速度后填充文字的旧预览也算过期；转图片路线只看扫描子集
    fillSignature: (engraveRoute === "image"
      ? rasterScanSignature(fillSettings)
      : fillSettingsSignature(fillSettings, { withFill: textUsesFill, withCut: textIsCut }))
      + (textUsesFill ? JSON.stringify(motionPayload) : ""),
    uploadedImagePath,
    imageWidthMm,
    imageHeightMm,
    imageEngravingMode,
    imageMode,
    imageExtras,
    midtoneTouched,
    machineMidtoneGamma: recommendedMidtoneGamma,
    // 图片同样按速度自动过扫描、套用双向扫描偏移表（r45）
    scanSignature: rasterScanSignature(fillSettings) + JSON.stringify(motionPayload),
    uploadedGcodePath,
    selectedMaterial,
    selectedThickness,
    customParams,
    customPower,
    customFeed,
    customPasses,
    presetParams: hasRecommendation
      ? `${powerPercent}/${recommendedFeedRate}/${recommendedPasses}${recommendedPixelSizeMm != null ? `/${recommendedPixelSizeMm}` : ""}`
      : "",
    pixelSizeMm: hasRecommendation ? recommendedPixelSizeMm : null,
    workArea: `${maxWidthMm}x${maxHeightMm}`,
    targetKey: machineParamSignature(paramSource),
  };
  const currentSignature = workbenchInputSignature(signatureInputs);
  const previewStale = Boolean(currentWorkflow?.workflow_id) && isWorkbenchPreviewStale(previewSignature, currentSignature);

  const signatureInputsRef = useRef(signatureInputs);
  signatureInputsRef.current = signatureInputs;
  const currentWorkflowRef = useRef(currentWorkflow);
  const previewSignatureRef = useRef(previewSignature);
  const previewStaleRef = useRef(previewStale);
  const connectionStatusRef = useRef(connectionStatus);
  currentWorkflowRef.current = currentWorkflow;
  previewSignatureRef.current = previewSignature;
  previewStaleRef.current = previewStale;
  connectionStatusRef.current = connectionStatus;

  // Overlay & Modals
  const [overlayStatus, setOverlayStatus] = useState("pending");
  const [sendProgress, setSendProgress] = useState(null);
  const [pollSafetyNotice, setPollSafetyNotice] = useState("");
  const pollingCleanupRef = useRef(null);
  useEffect(() => () => pollingCleanupRef.current?.(), []);
  const [showMaterialModal, setShowMaterialModal] = useState(false);
  const [materialModalData, setMaterialModalData] = useState(null);

  const effectiveMcpStatus = externalMcpStatus || mcpStatus;
  const lastLoggedPctRef = useRef(-1);

  // 最近任务回填（2026-11-26 / C1-6）：只改左侧表单，不碰当前预览；签名变了旧预览自动作废，要重新计算轨迹
  const handleRecallTask = (recall, workflow) => {
    if (!recall) return;
    pendingRecallFillPatchRef.current = null;
    const notes = [];
    if (recall.tool) setActiveTool(recall.tool);
    if (recall.text != null) setTextContent(recall.text);
    if (recall.fontSizeMm) setFontSizeMm(recall.fontSizeMm);
    if (recall.textStyle) setTextStyle(recall.textStyle);
    if (recall.textOrigin) setTextOrigin(recall.textOrigin);
    if (recall.textBorder) setTextBorder(recall.textBorder);
    if (recall.engraveRoute && recall.engraveRoute !== engraveRoute) {
      if (engraveRouteReadOnly) {
        notes.push("只读终端不能切换雕刻路线，保持当前路线");
      } else {
        void setEngraveRoute(recall.engraveRoute);
      }
    }
    if (recall.imagePath != null) {
      imageUploadSeqRef.current += 1;
      setUploadedImagePath(recall.imagePath);
      setUploadedImageName(recall.imageName || recall.imagePath);
      setUploadedImageThumb("");
    }
    if (recall.imageWidthMm != null) setImageWidthMm(recall.imageWidthMm);
    if (recall.imageHeightMm != null) setImageHeightMm(recall.imageHeightMm);
    if (recall.imageEngravingMode) setImageEngravingMode(recall.imageEngravingMode);
    if (recall.imageMode) setImageMode(recall.imageMode);
    if (recall.imageExtras) {
      const explicitRequestMidtone =
        workflow?.artifacts?.midtone_gamma_source === "request"
        && workflow?.input?.midtone_gamma != null
        && Number.isFinite(Number(workflow.input.midtone_gamma));
      if (explicitRequestMidtone) {
        setImageExtras({ ...recall.imageExtras, midtoneGamma: String(workflow.input.midtone_gamma) });
        setMidtoneTouched(true);
      } else {
        setImageExtras(recall.imageExtras);
        setMidtoneTouched(Boolean(recall.imageExtras.midtoneGamma));
      }
    }
    if (recall.gcodePath != null) {
      gcodeUploadSeqRef.current += 1;
      setUploadedGcodePath(recall.gcodePath);
      setUploadedGcodeName(recall.gcodeName || recall.gcodePath);
    }
    let nextMaterial = selectedMaterial;
    let nextThickness = selectedThickness;
    if (recall.material) {
      const hit = materials.find((m) => m.name === recall.material);
      if (hit) {
        nextMaterial = hit.name;
        setSelectedMaterial(hit.name);
        const thick = pickThicknessForMaterial(hit, recall.thickness || selectedThickness);
        if (thick) {
          nextThickness = thick;
          setSelectedThickness(thick);
        }
        if (recall.thickness && thick && String(thick) !== String(recall.thickness)) {
          notes.push(`材料库里没有 ${recall.thickness} mm，已选 ${thick} mm`);
        }
      } else {
        notes.push(`材料库里已没有“${recall.material}”，材料保持不变`);
      }
    }
    if (recall.fillSettingsPatch && Object.keys(recall.fillSettingsPatch).length > 0) {
      const recQueryChanged =
        (recall.tool && recall.tool !== activeTool)
        || nextMaterial !== selectedMaterial
        || String(nextThickness) !== String(selectedThickness)
        || (recall.textStyle && recall.textStyle !== textStyle)
        || (recall.imageEngravingMode && recall.imageEngravingMode !== imageEngravingMode);
      if (recQueryChanged) {
        pendingRecallFillPatchRef.current = recall.fillSettingsPatch;
      }
      updateFillSettings({ ...fillSettings, ...recall.fillSettingsPatch });
    }
    if (recall.custom) {
      setCustomParams(true);
      setCustomPower(recall.custom.power);
      setCustomFeed(recall.custom.feed);
      setCustomPasses(recall.custom.passes);
    } else {
      setCustomParams(false);
    }
    addLog(
      "PREVIEW",
      `已回填最近任务：${recentTaskLabel(workflow)}${notes.length ? `（${notes.join("；")}）` : ""}。请重新计算加工轨迹，开刻前仍需确认。`,
      notes.length ? "warn" : "info",
    );
  };

  // 切换连接方式、串口、波特率或网络控制器地址时作废进行中的握手探测（旧目标的结果不再回写）。
  // 连接状态的复位与断开统一由 main.jsx 按 connectedChannelTargetChanged 判断：只点另一张通道卡时后端仍连着原通道，
  // 这里不能再把状态置成未连接；所选通道没握手过的问题由开刻 / 续雕前的 connectedTargetMismatch 门禁拦截。
  const prevConnectionKeyRef = useRef(currentConnectionKey);
  const probeEpochRef = useRef(0);
  useEffect(() => {
    if (prevConnectionKeyRef.current !== currentConnectionKey) {
      prevConnectionKeyRef.current = currentConnectionKey;
      probeEpochRef.current += 1;
    }
  }, [currentConnectionKey]);

  // Save to local storage only for keys whose value actually changed
  const persistedRef = useRef({});
  useEffect(() => {
    const entries = [
      ["laser-forge-mat", selectedMaterial],
      ["laser-forge-thick", selectedThickness],
      ["laser-forge-text", textContent],
      ...(Number.isFinite(fontSizeMm) && fontSizeMm >= 1 && fontSizeMm <= 100
        ? [["laser-forge-font-size", String(fontSizeMm)]]
        : []),
      ["laser-forge-text-style", textStyle],
      ["laser-forge-text-border", JSON.stringify(textBorder)],
    ];
    for (const [key, val] of entries) {
      if (persistedRef.current[key] !== val) {
        persistedRef.current[key] = val;
        writeLocal(key, val);
      }
    }
  }, [
    selectedMaterial,
    selectedThickness,
    textContent,
    fontSizeMm,
    textStyle,
    textBorder,
  ]);

  // r40：把当前填充 / 切割设置存进材料库条目（只改图层设置，不动功率速度；扫描偏移与加速度不随材料保存）
  const saveFillToMaterial = () =>
    saveLayerOptionsToMaterial({
      withFill: textUsesFill && !textIsCut,
      withCut: textIsCut,
      errorTitle: "设置不对",
      onMissing: () =>
        showAlert("还没读到当前材料与厚度的材料库条目，请先在材料实验室保存参数", {
          title: "无法保存",
          tone: "warning",
        }),
      onSaved: (msg) => {
        addLog("MATERIAL", msg, "ok");
        bumpRecRefresh();
      },
    });

  const connectionForm = {
    connection_mode: connectionMode,
    port: serialPort,
    baudrate: String(baudrate),
    network_host: networkHost,
    network_telnet_port: String(telnetPort),
  };
  const connectionFormRef = useRef(connectionForm);
  connectionFormRef.current = connectionForm;
  const deviceConnectionRef = useRef(deviceConnection);
  deviceConnectionRef.current = deviceConnection;

  const [linkActionBusy, setLinkActionBusy] = useState(false);

  // 开刻/续雕前的快速连通性核验（复用全局共享 probeControllerConnection，始终读取最新 connectionFormRef）
  const verifyConnectionBeforeSend = async () => {
    const liveForm = connectionFormRef.current;
    const epoch = ++probeEpochRef.current;
    const outcome = await probeControllerConnection(postJson, liveForm);
    if (probeEpochRef.current !== epoch) return false;
    connectionStatusRef.current = outcome.status;
    setConnectionStatus(outcome.status);
    if (outcome.connected) {
      if (!outcome.deferredHandshake) {
        if (outcome.machineProfiles) {
          applyAuthoritativeMachineProfilesSnapshot(outcome.machineProfiles);
        }
        const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, liveForm, undefined, outcome.handshakeMeta);
        if (!outcome.profileClearedByBackend && synced?.identity_changed_notice) {
          void clearTargetMachineProfile(liveForm);
        }
        syncHardwareMachineFeatures(outcome.status?.features ?? null, liveForm);
        writeMachineMotion(outcome.machineLimits, liveForm);
      }
      addLog("DEVICE", outcome.text, outcome.logLevel || "ok");
    }
    return outcome.connected;
  };

  // 已连接的是另一通道（只点了另一张通道卡）：所选通道没握手过，不能拿原通道的“已连接”去发送，拦下并说明
  const blockIfConnectedElsewhere = (title, action = "发送") => {
    const msg = connectedChannelMismatchReason(connectionStatusRef.current, connectionFormRef.current);
    if (!msg) return false;
    addLog("GATE", `${action}被安全门禁拦截：${msg}`, "warn");
    showAlert(msg, { title, tone: "warning" });
    return true;
  };

  const handleQuickConnect = async () => {
    if (linkActionBusy || busy || framingBusy || !drawTargetReady(connectionForm)) return;
    setLinkActionBusy(true);
    addLog("DEVICE", `正在连接 ${drawTargetLabel(connectionForm)}…`, "info");
    try {
      const epoch = ++probeEpochRef.current;
      const outcome = await probeControllerConnection(postJson, connectionForm);
      if (probeEpochRef.current !== epoch) return;
      connectionStatusRef.current = outcome.status;
      setConnectionStatus(outcome.status);
      if (outcome.connected) {
        if (!outcome.deferredHandshake) {
          if (outcome.machineProfiles) {
            applyAuthoritativeMachineProfilesSnapshot(outcome.machineProfiles);
          }
          const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, connectionForm, undefined, outcome.handshakeMeta);
          if (!outcome.profileClearedByBackend && synced?.identity_changed_notice) {
            void clearTargetMachineProfile(connectionForm);
          }
          syncHardwareMachineFeatures(outcome.status?.features ?? null, connectionForm);
          writeMachineMotion(outcome.machineLimits, connectionForm);
        }
        addLog("DEVICE", outcome.text, outcome.logLevel || "ok");
      } else {
        addLog("DEVICE", outcome.text, outcome.logLevel || "warn");
        void showAlert(outcome.text, { title: "连接设备未成功", tone: "warning" });
      }
    } finally {
      setLinkActionBusy(false);
    }
  };

  const handleQuickDisconnect = async () => {
    if (linkActionBusy || busy || framingBusy) return;
    setLinkActionBusy(true);
    try {
      const res = await disconnectControllerConnection(postJson);
      if (!res.ok) {
        addLog("DEVICE", res.message, res.busy ? "warn" : "error");
        void showAlert(res.message, { title: "无法断开连接", tone: "warning" });
        return;
      }
      connectionStatusRef.current = res.status;
      setConnectionStatus(res.status);
      addLog("DEVICE", res.text, "info");
    } finally {
      setLinkActionBusy(false);
    }
  };

  // Generate Preview
  const handleGeneratePreview = async () => {
    if (busy || framingBusy) {
      addLog("PREVIEW", "当前正在解算或走边框，请稍候...", "warn");
      return;
    }

    if (currentWorkflow?.workflow_id && !previewStale) {
      const ok = await showConfirm("当前参数没有变化且已生成过加工轨迹，确认要重新计算并覆盖吗？", {
        title: "重新生成确认",
        confirmText: "重新生成预览",
        cancelText: "保留当前结果",
      });
      if (!ok) {
        addLog("PREVIEW", "已保留当前轨迹与 G-code", "info");
        return;
      }
    }

    if (activeTool === "text" && (!Number.isFinite(Number(fontSizeMm)) || Number(fontSizeMm) < 1 || Number(fontSizeMm) > 100)) {
      showAlert("请输入 1 ~ 100 mm 之间的有效字高", { title: "字高填写有误", tone: "warning" });
      return;
    }

    const manual = activeTool === "gcode" ? null : manualParamsPayload({
      enabled: customParams,
      powerPercent: customPower,
      feedRate: customFeed,
      passes: customPasses,
    });
    if (manual?.error) {
      showAlert(manual.error, { title: "自定义参数不对", tone: "warning" });
      return;
    }
    const manualField = manual ? { manual_params: manual } : {};
    const signatureSnapshot = currentSignature;

    setBusy(true);
    addLog("PREVIEW", `正在为 [${selectedMaterial} ${selectedThickness}mm] 解算激光加工轨迹与 G-code...`, "info");

    try {
      let res;
      if (activeTool === "text") {
        if (!textContent.trim()) {
          showAlert("请输入要雕刻的文字", { title: "缺少输入", tone: "warning" });
          setBusy(false);
          return;
        }
        const borderPayload = textBorderPayload({
          ...effectiveTextBorder,
          allowCutBorder: canCutBorder,
          maxWidthMm,
          maxHeightMm,
        });
        if (borderPayload.error) {
          showAlert(borderPayload.error, { title: "外框设置不对", tone: "warning" });
          setBusy(false);
          return;
        }
        // 雕刻路线不随请求发送：后端按全局开关（与语音同一条），工作台只按它显示可选刻法
        const spec = resolveTextStyle(textStyleEffective);
        const fillPayload = engraveRoute === "image"
          ? rasterScanPayload(fillSettings)
          : fillSettingsPayload(fillSettings, {
              withFill: spec.textFill !== "outline",
              withCut: spec.laserMode === "cut",
            });
        if (fillPayload.error) {
          showAlert(fillPayload.error, {
            title: engraveRoute === "image" ? "扫描设置不对" : (spec.laserMode === "cut" ? "切割或走刀设置不对" : "填充设置不对"),
            tone: "warning",
          });
          setBusy(false);
          return;
        }
        res = await postJson("/api/text-task/generate", {
          text: workbenchTextPayload(textContent),
          material: selectedMaterial,
          thickness_mm: Number(selectedThickness),
          font_size_mm: Number(fontSizeMm),
          laser_mode: spec.laserMode,
          engraving_mode: spec.engravingMode,
          text_fill: spec.textFill,
          origin: textOrigin,
          work_area_width_mm: maxWidthMm,
          work_area_height_mm: maxHeightMm,
          ...workbenchConnectionFields(deviceConnection),
          ...borderPayload,
          ...fillPayload,
          ...motionPayload,
          ...manualField,
        });
      } else if (activeTool === "image") {
        if (!uploadedImagePath) {
          showAlert("请先点击上方选择并上传一张图片", { title: "缺少图片", tone: "warning" });
          setBusy(false);
          return;
        }
        const imgExtra = imageParamsPayload({
          widthMm: imageWidthMm,
          heightMm: imageHeightMm,
          imageMode,
          extras: imageExtras,
          midtoneTouched: imageEngravingMode === "outline" ? false : midtoneTouched,
          maxWidthMm: Math.max(1000, maxWidthMm),
          maxHeightMm: Math.max(1000, maxHeightMm),
        });
        if (imgExtra.error) {
          showAlert(imgExtra.error, { title: "图片参数填写有误", tone: "warning" });
          setBusy(false);
          return;
        }
        const scanPayload = rasterScanPayload(fillSettings);
        if (scanPayload.error) {
          showAlert(scanPayload.error, { title: "扫描设置不对", tone: "warning" });
          setBusy(false);
          return;
        }
        res = await postJson("/api/workflow", {
          action: "preview",
          material: selectedMaterial,
          thickness_mm: Number(selectedThickness),
          source_type: "image",
          image_file: uploadedImagePath,
          laser_mode: "engrave",
          engraving_mode: imageEngravingMode === "outline" ? "outline" : "raster",
          ...(imageEngravingMode === "outline" ? {} : { defer_gcode: true }),
          work_area_width_mm: maxWidthMm,
          work_area_height_mm: maxHeightMm,
          ...workbenchConnectionFields(deviceConnection),
          ...imgExtra,
          ...scanPayload,
          ...motionPayload,
          ...manualField,
        });
      } else if (activeTool === "gcode") {
        if (!uploadedGcodePath) {
          showAlert("请先选择要加工的 .gcode / .nc 文件", { title: "缺少刀路文件", tone: "warning" });
          setBusy(false);
          return;
        }
        res = await postJson("/api/workflow", {
          action: "preview",
          material: selectedMaterial,
          thickness_mm: Number(selectedThickness),
          source_type: "gcode",
          gcode_file: uploadedGcodePath,
          ...workbenchConnectionFields(deviceConnection),
          ...motionPayload,
        });
      }

      setBusy(false);
      if (res?.ok && res.data?.success) {
        const wf = res.data.result;
        pollingCleanupRef.current?.();
        pollingCleanupRef.current = null;
        setOverlayStatus("pending");
        setSendProgress(null);
        setPollSafetyNotice("");
        setCurrentWorkflow(wf);
        setPreviewSignature(signatureSnapshot);
        await hydrateGeneratedWorkflowAssets(wf);
      } else {
        addLog("PREVIEW", res?.data?.result || "预览生成失败", "error");
        showAlert(res?.data?.result || "预览生成失败", { title: "预览生成失败", tone: "error" });
      }
    } catch (e) {
      setBusy(false);
      addLog("PREVIEW", `网络或内部异常: ${e.message}`, "error");
    }
  };

  // 采用调参建议、两点对位生成的新预览：都是独立的新 workflow（新 SHA），沿用原预览输入签名并在过期时拦截
  const adoptDerivedWorkflow = async (workflow, label) => {
    const check = checkDerivedWorkbenchAdoption({
      workflow,
      currentWorkflow: currentWorkflowRef.current,
      previewSignature: previewSignatureRef.current,
      previewStale: previewStaleRef.current,
      label,
    });
    if (!check.ok) {
      addLog("PREVIEW", check.reason, "warn");
      showAlert(check.reason, { title: "预览已过期 · 已拦截派生结果", tone: "warning" });
      return;
    }
    const feedbackInputs = workbenchFeedbackInputs(workflow, signatureInputsRef.current);
    if (feedbackInputs) {
      setCustomParams(feedbackInputs.customParams);
      setCustomPower(feedbackInputs.customPower);
      setCustomFeed(feedbackInputs.customFeed);
      setCustomPasses(feedbackInputs.customPasses);
    }
    setPreviewSignature(feedbackInputs?.signature || check.inheritedSignature);
    pollingCleanupRef.current?.();
    pollingCleanupRef.current = null;
    setCurrentWorkflow(workflow);
    setOverlayStatus("pending");
    setSendProgress(null);
    setPollSafetyNotice("");
    await hydrateDerivedWorkflowAssets(workflow, label);
  };

  // 先走边框（会真实驱动激光头移动，单击不得直接执行，须先经 showConfirm 二次确认，runExclusive 防连点重入）
  const framingFlowRef = useRef(false);
  const handleFraming = async () => {
    if (busy || framingBusy) return undefined;
    return runExclusive(framingFlowRef, framingFlow);
  };
  const framingFlow = async () => {
    if (busy || framingBusy || !currentWorkflow?.workflow_id) return;
    if (previewStale) {
      showAlert("左侧参数已改动，请先点击【重新生成轨迹】再走边框。", { title: "预览已过期", tone: "warning" });
      return;
    }
    if (!drawTargetReady(connectionForm)) {
      showAlert(
        connectionMode === "serial" ? "请先点击顶栏硬件状态或「修改连接」选择有效串口" : "请先点击顶栏硬件状态或「修改连接」填写控制器 IP 地址",
        { title: "尚未指定雕刻机", tone: "warning" },
      );
      return;
    }
    if (blockIfConnectedElsewhere("走边框失败 · 所选通道未连接", "走边框")) return;
    if (isExternalMachineBusy(connectionStatusRef.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef.current);
      addLog("FRAMING", reason, "warn");
      showAlert(reason, { title: "激光机正在运行", tone: "warning" });
      return;
    }
    const expectedTargetKey = connectionTargetKey(connectionFormRef.current);
    const req = framingRequest(currentWorkflow, drawConnectionPayload(connectionForm), { shape: framingShape });
    if (!req) {
      showAlert("当前刀路没有相对起点的边框范围（外部导入刀路起点由文件自身决定），无法直接走边框。", {
        title: "不支持走边框",
        tone: "info",
      });
      return;
    }
    const w = Math.round((req.max_x - req.min_x) * 10) / 10;
    const h = Math.round((req.max_y - req.min_y) * 10) / 10;
    const targetName = drawTargetLabel(connectionForm);
    const confirmed = await showConfirm(
      `目标设备：${targetName}\n激光头将从当前位置出发，${framingShapeText(req)}绕一圈再回到原处（默认不出光）。\n请确认机器周围无障碍物；运行期间顶栏急停可随时停止。`,
      {
        title: "确认先走边框（机器将移动）",
        tone: "warning",
        confirmText: "开始走边框",
        cancelText: "取消",
      },
    );
    if (!confirmed) return;
    if (previewStaleRef.current || currentWorkflowRef.current?.workflow_id !== currentWorkflow?.workflow_id) {
      addLog("FRAMING", "确认期间参数或预览已变更，已拦截走边框", "warn");
      showAlert("确认期间左侧参数或预览已变化，请先重新生成轨迹后再走边框。", { title: "预览已变更 · 拦截走边框", tone: "warning" });
      return;
    }
    // 确认期间可能又点了另一张通道卡或改了目标：按最新 ref 再拦一次
    if (blockIfConnectedElsewhere("走边框失败 · 所选通道未连接", "走边框")) return;
    if (connectionTargetKey(connectionFormRef.current) !== expectedTargetKey) {
      addLog("FRAMING", "确认期间连接目标已变更，已拦截走边框", "warn");
      showAlert("确认期间目标设备已变更，请核对设备后再重新走边框。", { title: "目标设备已变更 · 拦截走边框", tone: "warning" });
      return;
    }
    if (isExternalMachineBusy(connectionStatusRef.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef.current);
      addLog("FRAMING", reason, "warn");
      showAlert(reason, { title: "激光机正在运行", tone: "warning" });
      return;
    }

    setFramingBusy(true);
    addLog("FRAMING", `正在向 ${targetName} 请求走边框（${w} × ${h} mm，不出光）...`, "info");
    try {
      const res = await postJson("/api/device/framing", req);
      if (isApprovalRequiredResponse(res)) {
        const msg = approvalPendingMessage(res, "走边框");
        addLog("FRAMING", msg, "warn");
        showAlert(msg, { title: "等待桌面审批", tone: "info" });
      } else if (res.ok && res.data?.success) {
        const dryNote = res.data?.result?.dry_run ? "空跑模式已拦截出光" : "未出光";
        addLog("FRAMING", `走边框完成（${w} × ${h} mm，${dryNote}），确认木牌位置无误后可点击【开始雕刻】`, "ok");
      } else {
        const reason = (typeof res.data?.result === "string" && res.data.result) || "走边框未完成";
        addLog("FRAMING", `走边框未完成：${reason}`, "error");
        showAlert(reason, { title: "走边框未完成", tone: "error" });
      }
    } catch (e) {
      addLog("FRAMING", `走边框网络异常：${e.message}`, "error");
      showAlert(`走边框请求异常：${e.message}`, { title: "走边框失败", tone: "error" });
    } finally {
      setFramingBusy(false);
    }
  };

  // 导出当前 G-code 刀路（统一走 saveFile.js::exportFile，不用 <a download>；未加载文本时按需拉取并防连点重入）
  const handleExportGcode = async () => {
    if (exportInFlightRef.current) return;
    exportInFlightRef.current = true;
    try {
      const text = gcodeText || (await ensureGcodeText());
      if (!text) return;
      const rawName = currentWorkflow?.artifacts?.gcode_file || `${currentWorkflow?.workflow_id || "toolpath"}.gcode`;
      const filename = String(rawName).split(/[\\/]/).pop() || "toolpath.gcode";
      const blob = new Blob([text], { type: "text/plain;charset=utf-8" });
      const saved = await exportFile(blob, filename, "G-code 刀路");
      if (!saved?.cancelled) {
        addLog("EXPORT", `已导出 G-code 刀路文件: ${saved?.path || filename}`, "ok");
      }
    } catch (e) {
      addLog("EXPORT", `导出 G-code 失败: ${e.message}`, "error");
      showAlert(`导出失败：${e.message}`, { title: "导出失败", tone: "error" });
    } finally {
      exportInFlightRef.current = false;
    }
  };

  // 温和取消（记录已完成行数断点，机器停稳后可断点续雕）
  const handleCancelJob = async () => {
    if (!currentWorkflow?.workflow_id) return;
    const confirmed = await showConfirm(
      "将停止后续刀路发送并走安全停机序列，记录当前已完成行号以便之后断点续雕。\n（若遇紧急异常请直接点红色「0x18 急停」或按机器实体急停）",
      {
        title: "暂停并取消当前雕刻",
        tone: "warning",
        confirmText: "取消加工",
        cancelText: "继续雕刻",
      },
    );
    if (!confirmed) return;
    try {
      const res = await postJson("/api/workflow", {
        action: "cancel",
        workflow_id: currentWorkflow.workflow_id,
      });
      if (res.ok && res.data?.success) {
        addLog("CANCEL", "已发出取消请求，等待控制器停稳并更新断点状态（请求发出不等于机器已物理停机）", "warn");
      } else {
        const reason = res.data?.result || "取消请求未成功";
        addLog("CANCEL", reason, "error");
        showAlert(reason, { title: "取消未成功", tone: "error" });
      }
    } catch (e) {
      addLog("CANCEL", `取消请求异常: ${e.message}`, "error");
    }
  };

  // 点了开始之后还要等刀路落盘 / 自动握手；期间按过急停就放弃，绝不接着发送
  const abandonedByEstop = (pressCount, action) => {
    if (estopPressCount() === pressCount) return false;
    addLog("GATE", `已按急停，${action}已放弃`, "warn");
    return true;
  };

  // Confirm Send：等刀路落盘与等确认框期间连点按钮只跑一条流程（runExclusive 防重入）
  const confirmSendFlowRef = useRef(false);
  const handleConfirmSend = () => {
    if (sendInFlightRef.current) return undefined;
    return runExclusive(confirmSendFlowRef, confirmSendFlow);
  };
  const confirmSendFlow = async () => {
    if (!currentWorkflow?.workflow_id) {
      showAlert("请先点击【计算加工轨迹】，预览并确认加工参数后方可发送", { title: "尚未生成预览", tone: "warning" });
      return;
    }
    if (previewStale) {
      showAlert(
        "左侧内容、材料或参数已修改，当前预览仍是上一轮的旧刀路！请先点击【重新生成轨迹】核对新预览后再开始雕刻。",
        { title: "预览已过期 · 已拦截旧刀路", tone: "warning" },
      );
      return;
    }

    const pressCount = estopPressCount();
    const expectedWorkflowId = currentWorkflow.workflow_id;
    let workflowForPrompt = currentWorkflow;
    if (
      currentWorkflow?.artifacts?.gcode_materializing
      && !(currentWorkflow.confirmation_snapshot?.gcode_sha256 || currentWorkflow.artifacts?.gcode_sha256)
    ) {
      try {
        for (let attempt = 0; attempt < 20; attempt += 1) {
          const statusRes = await postJson("/api/workflow", {
            action: "status",
            workflow_id: expectedWorkflowId,
          });
          if (previewStaleRef.current || currentWorkflowRef.current?.workflow_id !== expectedWorkflowId) {
            addLog("GATE", "等待刀路准备期间参数或预览已变更，已拦截旧刀路发送", "warn");
            showAlert("等待刀路准备期间左侧内容或工艺参数已修改，已拦截旧刀路发送！请先重新生成轨迹。", {
              title: "预览已过期 · 已拦截旧刀路",
              tone: "warning",
            });
            return;
          }
          if (statusRes?.ok && statusRes.data?.success && statusRes.data.result?.workflow_id === expectedWorkflowId) {
            workflowForPrompt = statusRes.data.result;
            setCurrentWorkflow(workflowForPrompt);
            const readySha = workflowForPrompt.confirmation_snapshot?.gcode_sha256 || workflowForPrompt.artifacts?.gcode_sha256;
            if (!workflowForPrompt.artifacts?.gcode_materializing || readySha) {
              break;
            }
          } else {
            break;
          }
          await new Promise((resolve) => setTimeout(resolve, 50));
          if (previewStaleRef.current || currentWorkflowRef.current?.workflow_id !== expectedWorkflowId) {
            addLog("GATE", "等待刀路准备期间参数或预览已变更，已拦截旧刀路发送", "warn");
            showAlert("等待刀路准备期间左侧内容或工艺参数已修改，已拦截旧刀路发送！请先重新生成轨迹。", {
              title: "预览已过期 · 已拦截旧刀路",
              tone: "warning",
            });
            return;
          }
        }
      } catch {
        // 状态刷新失败不阻断，后续 confirm_send 仍由后端阻塞等待落盘并复核物理 SHA-256
      }
      if (previewStaleRef.current || currentWorkflowRef.current?.workflow_id !== expectedWorkflowId) {
        addLog("GATE", "确认前参数或预览已变更，已拦截旧刀路发送", "warn");
        showAlert("确认前左侧内容或工艺参数已修改，已拦截旧刀路发送！请先重新生成轨迹。", {
          title: "预览已过期 · 已拦截旧刀路",
          tone: "warning",
        });
        return;
      }
    }

    if (abandonedByEstop(pressCount, "本次发送")) return;
    if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) return;
    if (isExternalMachineBusy(connectionStatusRef.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef.current);
      addLog("GATE", `发送被安全门禁拦截：${reason}`, "warn");
      showAlert(reason, { title: "发送失败 · 激光机正在运行", tone: "warning", confirmText: "知道了" });
      return;
    }
    // 上面可能等过刀路落盘：确认框显示的目标、软限位提示与确认后复核用的目标必须取自同一时刻的最新值，
    // 不能框里写的是点击时的旧目标、实际却发到等待期间切换的新目标
    const liveForm = connectionFormRef.current;
    const expectedTargetKey = connectionTargetKey(liveForm);
    const targetName = drawTargetReady(liveForm) ? drawTargetLabel(liveForm) : "";
    const safetyWarning = resolveSoftLimitSendWarning(liveForm, undefined, connectionStatusRef.current);
    const prompt = workbenchConfirmSendPrompt({
      workflow: workflowForPrompt,
      material: selectedMaterial,
      thickness: selectedThickness,
      targetLabel: targetName
        || (liveForm.connection_mode === "serial"
          ? liveForm.port || "未选串口"
          : `${liveForm.network_host || "未填 IP"}:${liveForm.network_telnet_port}`),
      dimensions,
      lastSentSha256,
      safetyWarning,
      controllerOverride,
      dryRunStatus,
    });
    const confirmed = await showConfirm(prompt.message, {
      title: prompt.title,
      tone: "warning",
      danger: prompt.danger,
      confirmText: prompt.confirmText,
      cancelText: "取消",
      origin: prompt.origin,
    });
    if (!confirmed) {
      addLog("DISPATCH", "已取消本次开刻确认，机器未启动", "info");
      return;
    }
    if (previewStaleRef.current || currentWorkflowRef.current?.workflow_id !== currentWorkflow.workflow_id) {
      addLog("GATE", "确认期间参数或预览已变更，已拦截旧刀路发送", "warn");
      showAlert("确认期间左侧内容或工艺参数已修改，已拦截旧刀路发送！请先重新生成轨迹。", { title: "预览已过期 · 已拦截旧刀路", tone: "warning" });
      return;
    }

    if (sendInFlightRef.current) return;
    sendInFlightRef.current = true;
    const prevOverlayStatus = overlayStatus;
    // 确认后立刻锁入 preparing，消除自动握手期间按钮仍可重复点击导致的双发窗口
    setOverlayStatus("preparing");
    try {
      const deviceConnection = deviceConnectionRef.current;
      if (blockIfConnectedElsewhere("发送失败 · 所选通道未连接")) {
        setOverlayStatus(prevOverlayStatus);
        return;
      }
      if (connectionTargetKey(connectionFormRef.current) !== expectedTargetKey) {
        setOverlayStatus(prevOverlayStatus);
        addLog("GATE", "确认期间连接目标已变更，已拦截发送", "warn");
        showAlert("确认期间目标设备已变更，请核对设备后再重新点击开始雕刻。", { title: "目标设备已变更 · 拦截发送", tone: "warning" });
        return;
      }
      // 优化 2: 点击确认开刻后自动兜底校验握手（读取最新 connectionStatusRef 防止确认框悬停期间掉线）
      let isConnected = connectionStatusRef.current?.connected;
      if (!isConnected) {
        addLog("GATE", "检测到硬件尚未握手，正在自动执行快速握手校验...", "info");
        isConnected = await verifyConnectionBeforeSend();
        if (abandonedByEstop(pressCount, "本次发送")) {
          setOverlayStatus(prevOverlayStatus);
          return;
        }
        if (previewStaleRef.current || currentWorkflowRef.current?.workflow_id !== currentWorkflow.workflow_id) {
          setOverlayStatus(prevOverlayStatus);
          addLog("GATE", "自动握手期间参数或预览已变更，已拦截旧刀路发送", "warn");
          showAlert("自动握手期间左侧内容或工艺参数已修改，已拦截旧刀路发送！请先重新生成轨迹。", { title: "预览已过期 · 已拦截旧刀路", tone: "warning" });
          return;
        }
        if (connectionTargetKey(connectionFormRef.current) !== expectedTargetKey) {
          setOverlayStatus(prevOverlayStatus);
          addLog("GATE", "自动握手期间连接目标已变更，已拦截发送", "warn");
          showAlert("握手校验期间目标设备已变更，请核对设备后再重新点击开始雕刻。", { title: "目标设备已变更 · 拦截发送", tone: "warning" });
          return;
        }
      }

      // 强连通性前置硬门禁：如果设备确实未连接，严禁下发伪发送，坚决报错拦截
      if (!isConnected) {
        setOverlayStatus(prevOverlayStatus);
        const liveForm = connectionFormRef.current;
        const hint = liveForm.connection_mode === "serial"
          ? `未检测到有效串口连接（当前串口: ${liveForm.port || "未选择"}）。请确保 USB 数据线已插入且驱动正常！`
          : `未检测到网络控制器连接（当前设备: ${liveForm.network_host || "未填写 IP"}:${liveForm.network_telnet_port}）。请确保控制器已开机且局域网可达！`;
        addLog("GATE", `发送被安全门禁拦截：${hint}`, "error");
        showAlert(hint, { title: "发送失败 · 设备未连接", tone: "error", confirmText: "知道了" });
        return;
      }
      if (isExternalMachineBusy(connectionStatusRef.current, false)) {
        setOverlayStatus(prevOverlayStatus);
        const reason = externalMachineBusyReason(connectionStatusRef.current);
        addLog("GATE", `发送被安全门禁拦截：${reason}`, "warn");
        showAlert(reason, { title: "发送失败 · 激光机正在运行", tone: "warning", confirmText: "知道了" });
        return;
      }

      lastLoggedPctRef.current = -1;
      addLog("DISPATCH", "安全门禁校验通过，开始逐行下发加工指令...", "info");

      const liveDeviceConnection = deviceConnectionRef.current;
      const payload = buildConfirmSendPayload(
        currentWorkflow.workflow_id,
        workbenchConnectionFields(liveDeviceConnection),
      );
      trackInFlight(currentWorkflow.workflow_id, estopTargetArgs(connectionFormRef.current));

      const res = await postJson("/api/workflow", payload);
      if (isApprovalRequiredResponse(res)) {
        settleInFlight(currentWorkflow.workflow_id);
        const msg = approvalPendingMessage(res, "开始雕刻");
        setOverlayStatus("pending");
        addLog("DISPATCH", msg, "warn");
        showAlert(msg, { title: "等待桌面审批", tone: "info" });
      } else if (res.ok && res.data?.success) {
        const confirmedSha = prompt.sha256
          || res.data.result?.confirmation_snapshot?.gcode_sha256
          || res.data.result?.artifacts?.gcode_sha256
          || "";
        if (confirmedSha) {
          setLastSentSha256(confirmedSha);
          writeLocal("laser-forge-last-sent-sha256", confirmedSha);
        }
        const sr = res.data.result?.send_result || {};
        const resolvedTarget = estopTargetFromDescription(sr.target);
        if (resolvedTarget) trackInFlight(currentWorkflow.workflow_id, resolvedTarget);
        const total = sr.total_lines || gcodeLineCount;
        const parsedProgress = sendProgressFromResult(sr);
        const initialProgress = parsedProgress
          ? { ...parsedProgress, sent: 0, total }
          : { sent: 0, total, target: sr.target || "" };
        setSendProgress(initialProgress);
        if (Array.isArray(initialProgress.warnings)) {
          for (const warn of initialProgress.warnings) {
            addLog("GATE", warn, "warn");
          }
        }
        addLog("STREAM", `进度同步: 0% (0 / ${total} 行)`, "info");
        setOverlayStatus("running");
        startStatusPolling(currentWorkflow.workflow_id, initialProgress);
      } else if (res.status === 0) {
        // 网络中断或超时：后端可能已启动激光任务，严禁报失败或放开重发，立刻补全目标并拉起原任务轮询以保留急停绑定
        const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
        setSendProgress((prev) => sendProgressForUnknownResult(prev, gcodeLineCount, canonicalTarget));
        const warn = "发送请求断连或超时，后端可能已开始加工，正在持续查询原任务状态，请勿重复发送；必要时请按急停。";
        setOverlayStatus("running");
        setPollSafetyNotice(warn);
        addLog("DISPATCH", warn, "warn");
        showAlert(warn, { title: "发送结果未知 · 禁止盲目重发", tone: "warning" });
        startStatusPolling(currentWorkflow.workflow_id);
      } else {
        settleInFlight(currentWorkflow.workflow_id);
        const sendError = parseConfirmSendError(res, "发送门禁拦截或连接失败");
        const isMachineMismatch = sendError.kind === "preview_machine_mismatch";
        setOverlayStatus(isMachineMismatch ? "pending" : "failed");
        addLog("DISPATCH", sendError.message, isMachineMismatch ? "warn" : "error");
        showAlert(sendError.message, {
          title: sendError.title,
          tone: isMachineMismatch ? "warning" : "error",
        });
      }
    } catch (e) {
      const deviceConnection = deviceConnectionRef.current;
      const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
      setSendProgress((prev) => sendProgressForUnknownResult(prev, gcodeLineCount, canonicalTarget));
      const warn = `发送网络异常（${e.message}），后端可能已启动任务，正在查询原任务状态，请勿重复发送。`;
      setOverlayStatus("running");
      setPollSafetyNotice(warn);
      addLog("DISPATCH", warn, "warn");
      startStatusPolling(currentWorkflow.workflow_id);
    } finally {
      sendInFlightRef.current = false;
    }
  };

  // Resume Send (断点续雕：从设备证实完成的断点行之后继续下发剩余 G-code；runExclusive 防连点重入)
  const resumeSendFlowRef = useRef(false);
  const handleResumeSend = async () => {
    if (sendInFlightRef.current) return undefined;
    return runExclusive(resumeSendFlowRef, resumeSendFlow);
  };
  const resumeSendFlow = async () => {
    if (!currentWorkflow?.workflow_id) return;
    if (previewStale) {
      addLog("GATE", "左侧参数已改动，当前中断任务已过期，禁止带新参数续雕旧刀路", "warn");
      showAlert(
        "左侧输入或工艺参数已修改，禁止在旧刀路上直接断点续雕！请先点击左侧「重新生成轨迹」或还原参数。",
        { title: "参数已变更 · 拦截续雕", tone: "warning" },
      );
      return;
    }
    const pressCount = estopPressCount();
    if (!canResumeJob(sendProgress, overlayStatus, dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined)) return;

    if (blockIfConnectedElsewhere("断点续雕失败 · 所选通道未连接")) return;
    if (isExternalMachineBusy(connectionStatusRef.current, false)) {
      const reason = externalMachineBusyReason(connectionStatusRef.current);
      addLog("GATE", `续雕被安全门禁拦截：${reason}`, "warn");
      showAlert(reason, { title: "断点续雕失败 · 激光机正在运行", tone: "warning" });
      return;
    }
    const expectedTargetKey = connectionTargetKey(connectionFormRef.current);
    const startLine = getResumeStartLine(sendProgress);
    const totalLines = sendProgress?.total || 0;
    const targetName = drawTargetReady(connectionForm) ? drawTargetLabel(connectionForm) : "";
    const safetyWarning = resolveSoftLimitSendWarning(connectionForm, undefined, connectionStatus);
    const resumePrompt = workbenchResumeSendPrompt({
      workflow: currentWorkflow,
      material: selectedMaterial,
      thickness: selectedThickness,
      targetLabel:
        targetName ||
        (connectionMode === "serial"
          ? serialPort || "未选串口"
          : `${networkHost || "未填 IP"}:${telnetPort}`),
      startLine,
      totalLines,
      safetyWarning,
      sendWarnings: sendProgress?.warnings,
      controllerOverride,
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
      addLog("DISPATCH", "已取消断点续雕确认，机器未启动", "info");
      return;
    }
    if (previewStaleRef.current || currentWorkflowRef.current?.workflow_id !== currentWorkflow.workflow_id) {
      addLog("GATE", "确认期间参数已改动，已拦截旧刀路续雕", "warn");
      showAlert("确认期间左侧参数已修改，已拦截旧刀路断点续雕！", { title: "参数已变更 · 拦截续雕", tone: "warning" });
      return;
    }

    if (sendInFlightRef.current) return;
    sendInFlightRef.current = true;
    const prevOverlayStatus = overlayStatus;
    setOverlayStatus("preparing");
    try {
      const deviceConnection = deviceConnectionRef.current;
      if (blockIfConnectedElsewhere("断点续雕失败 · 所选通道未连接")) {
        setOverlayStatus(prevOverlayStatus);
        return;
      }
      if (connectionTargetKey(connectionFormRef.current) !== expectedTargetKey) {
        setOverlayStatus(prevOverlayStatus);
        addLog("GATE", "确认期间连接目标已变更，已拦截续雕", "warn");
        showAlert("确认期间目标设备已变更，请核对设备后再重试断点续雕。", { title: "目标设备已变更 · 拦截续雕", tone: "warning" });
        return;
      }
      let isConnected = connectionStatusRef.current?.connected;
      if (!isConnected) {
        addLog("GATE", "正在自动执行快速握手校验...", "info");
        isConnected = await verifyConnectionBeforeSend();
        if (abandonedByEstop(pressCount, "断点续雕")) {
          setOverlayStatus(prevOverlayStatus);
          return;
        }
        if (previewStaleRef.current || currentWorkflowRef.current?.workflow_id !== currentWorkflow.workflow_id) {
          setOverlayStatus(prevOverlayStatus);
          addLog("GATE", "自动握手期间参数已改动，已拦截旧刀路续雕", "warn");
          showAlert("自动握手期间左侧参数已修改，已拦截旧刀路断点续雕！", { title: "参数已变更 · 拦截续雕", tone: "warning" });
          return;
        }
        if (connectionTargetKey(connectionFormRef.current) !== expectedTargetKey) {
          setOverlayStatus(prevOverlayStatus);
          addLog("GATE", "自动握手期间连接目标已变更，已拦截续雕", "warn");
          showAlert("握手校验期间目标设备已变更，请核对设备后再重试断点续雕。", { title: "目标设备已变更 · 拦截续雕", tone: "warning" });
          return;
        }
      }
      if (!isConnected) {
        setOverlayStatus(prevOverlayStatus);
        showAlert("未检测到控制器连接，请确认设备已开机并完成握手！", { title: "断点续雕失败", tone: "error" });
        return;
      }
      if (isExternalMachineBusy(connectionStatusRef.current, false)) {
        setOverlayStatus(prevOverlayStatus);
        const reason = externalMachineBusyReason(connectionStatusRef.current);
        addLog("GATE", `续雕被安全门禁拦截：${reason}`, "warn");
        showAlert(reason, { title: "断点续雕失败 · 激光机正在运行", tone: "warning" });
        return;
      }

      addLog("DISPATCH", `正在从第 ${startLine} 行发起断点续雕，剩余代码即将继续流式下发...`, "info");

      const liveDeviceConnection = deviceConnectionRef.current;
      const payload = {
        action: "resume",
        workflow_id: currentWorkflow.workflow_id,
        confirmed: true,
        ...workbenchConnectionFields(liveDeviceConnection),
      };
      trackInFlight(currentWorkflow.workflow_id, estopTargetArgs(connectionFormRef.current));

      const res = await postJson("/api/workflow", payload);
      if (isApprovalRequiredResponse(res)) {
        settleInFlight(currentWorkflow.workflow_id);
        const msg = approvalPendingMessage(res, "断点续雕");
        setOverlayStatus(prevOverlayStatus);
        addLog("DISPATCH", msg, "warn");
        showAlert(msg, { title: "等待桌面审批", tone: "info" });
      } else if (res.ok && res.data?.success) {
        const sr = res.data.result?.send_result || {};
        const resolvedTarget = estopTargetFromDescription(sr.target);
        if (resolvedTarget) trackInFlight(currentWorkflow.workflow_id, resolvedTarget);
        const total = sr.total_lines || sendProgress?.total || 0;
        const sent = sr.lines_sent || sendProgress?.sent || 0;
        const nextProgress = sendProgressFromResult(sr) || { sent, total, target: sr.target || "" };
        setSendProgress(nextProgress);
        if (Array.isArray(nextProgress.warnings)) {
          for (const warn of nextProgress.warnings) {
            addLog("GATE", warn, "warn");
          }
        }
        addLog("STREAM", `断点续雕已启动：正在从第 ${startLine}/${total} 行继续执行`, "ok");
        setOverlayStatus("running");
        startStatusPolling(currentWorkflow.workflow_id, nextProgress);
      } else if (res.status === 0) {
        const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
        setSendProgress((prev) => sendProgressForUnknownResult(prev, gcodeLineCount, canonicalTarget));
        const warn = "断点续雕请求断连或超时，后端可能已恢复加工，正在持续查询原任务状态，请勿重复续雕；必要时请按急停。";
        setOverlayStatus("running");
        setPollSafetyNotice(warn);
        addLog("DISPATCH", warn, "warn");
        showAlert(warn, { title: "续雕结果未知 · 禁止盲目重发", tone: "warning" });
        startStatusPolling(currentWorkflow.workflow_id);
      } else {
        settleInFlight(currentWorkflow.workflow_id);
        setOverlayStatus("failed");
        const reason = res.data?.result || "断点恢复失败";
        addLog("DISPATCH", reason, "error");
        showAlert(reason, { title: "断点恢复失败", tone: "error" });
      }
    } catch (e) {
      const deviceConnection = deviceConnectionRef.current;
      const canonicalTarget = workbenchCanonicalTarget(deviceConnection);
      setSendProgress((prev) => sendProgressForUnknownResult(prev, gcodeLineCount, canonicalTarget));
      const warn = `恢复发送网络异常（${e.message}），后端可能已启动续雕，正在查询原任务状态，请勿重复续雕。`;
      setOverlayStatus("running");
      setPollSafetyNotice(warn);
      addLog("DISPATCH", warn, "warn");
      startStatusPolling(currentWorkflow.workflow_id);
    } finally {
      sendInFlightRef.current = false;
    }
  };

  // Query errors preserve the last known job state and never remove its stop controls.
  const startStatusPolling = (workflowId, initialProgress = sendProgress) => {
    pollingCleanupRef.current?.();
    let state = { id:workflowId, kind:"workflow", status:"sending", progress:initialProgress };
    const stop = startJobPolling(
      (signal) => postJson("/api/workflow", { action:"status", workflow_id:workflowId }, { signal }),
      (res) => {
        state = applyJobPoll(state, workflowId, "workflow", res);
        if (state.connectionLost) {
          setPollSafetyNotice("状态未知：无法查询设备，机器可能仍在运行。正在重试，请保留急停并到现场确认。");
          if (state.pollFailures === 1) addLog("POLL", "设备状态暂时未知，继续查询；不把通信异常当作停机", "warn");
          return;
        }
        setPollSafetyNotice((notice) => notice.startsWith("状态未知") ? "" : notice);
        const sr = res.data.result?.send_result || {};
        if (sr.last_status_report) {
          recordControllerOverride(sr.target || state.progress?.target || currentConnectionTarget, sr.last_status_report);
          setControllerOverride(readControllerOverride(currentConnectionTargetRef.current));
        }
        const fromSr = sendProgressFromResult(sr);
        if (fromSr && fromSr.total > 0) {
          setSendProgress((prev) => ({
            ...fromSr,
            ...(!fromSr.warnings?.length && prev?.warnings?.length ? { warnings: prev.warnings } : {}),
            ...(!fromSr.last_status_report && prev?.last_status_report ? { last_status_report: prev.last_status_report } : {}),
          }));
          const pct = Math.min(100, Math.round(fromSr.sent / fromSr.total * 100));
          if (pct > 0 && pct % 25 === 0 && pct !== lastLoggedPctRef.current) {
            lastLoggedPctRef.current = pct;
            addLog("STREAM", `进度同步: ${pct}% (${fromSr.sent} 行)`, "info");
          }
        } else if (state.progress) {
          setSendProgress((prev) => ({
            ...state.progress,
            target: sr.target || prev?.target || "",
            phase: sr.phase,
            ...(sr.last_status_report || prev?.last_status_report
              ? { last_status_report: sr.last_status_report || prev?.last_status_report }
              : {}),
          }));
          const pct = Math.min(100, Math.round(state.progress.sent / state.progress.total * 100));
          if (pct > 0 && pct % 25 === 0 && pct !== lastLoggedPctRef.current) {
            lastLoggedPctRef.current = pct;
            addLog("STREAM", `进度同步: ${pct}% (${state.progress.sent} 行)`, "info");
          }
        }
        setOverlayStatus(state.status);
        if (TERMINAL_STATUSES.has(state.status)) {
          stop();
          settleInFlight(workflowId);
          if (pollingCleanupRef.current === stop) pollingCleanupRef.current = null;
          if (state.status === "completed") {
            addLog("SUCCESS", `[成功] ${sr.total_lines || state.progress?.total || 0} 行已确认，控制器完成状态已核验`, "ok");
          } else {
            addLog("TERMINAL", `任务记录为 ${state.status}：${sr.error || "请到设备旁确认实际状态"}`, "warn");
          }
        }
      },
    );
    pollingCleanupRef.current = stop;
  };

  const estopTarget = () => estopTargetArgs({
    connection_mode: connectionMode,
    port: serialPort,
    baudrate,
    network_host: networkHost,
    network_telnet_port: telnetPort,
  });
  // 急停（2026-11-05）：先按任务编号走原设备通道；任务已不在后端登记表（刚全量发送完等）或通道挂起时
  // 改按本页设备目标新开连接写 0x18，不再只提示失败。顶栏常驻急停若未停掉本页同一 running 设备任务
  // （如后端仅停了 unknown 旧记录或其他设备），同样由 `usePageEmergencyStop` 向本页设备目标补发。
  const handleEStop = usePageEmergencyStop(
    () => withConnectedEstopTarget(
      visibleEstopContext(currentWorkflow?.workflow_id, estopTarget(), sendProgress?.target),
      connectionStatusRef.current,
    ),
    (outcome, run) => {
      const sent = outcome.kind === "sent";
      const message = sent
        ? `${outcome.message || "急停 0x18 已发送"}。停止请求已发送，但尚未确认设备已停止。请到设备旁确认，软件复位不能代替实体急停。`
        : `${outcome.message || "停止请求发送失败"}。请立即使用实体急停。`;
      setPollSafetyNotice(message);
      addLog("ESTOP", message, sent ? "warn" : "error");
      void showEstopResult(message, { run, title:sent ? "停止请求已发送" : "停止未确认", tone:sent ? "warning" : "error" });
    },
  );

  return (
    <div className="home-page ob-page">
      {/* 左窄右宽双栏：左 ①②③ 输入（16 列）；右 ④ 加工监视舱 + 加工反馈（32 列）；底部 控制台抽屉 */}
      <WorkbenchCanvas>
        <WorkbenchLinkCard
          connectionForm={connectionForm}
          connectionStatus={connectionStatus}
          onOpenConnection={onOpenConnection}
          onConnect={handleQuickConnect}
          onDisconnect={handleQuickDisconnect}
          busy={linkActionBusy || busy || framingBusy}
          hasActiveJob={Array.isArray(activeJobs) && activeJobs.length > 0}
        />

        <WbCard id="source" className="hud-card ob-card" label="加工内容">
          <FoldHeader id="wb-source" title="加工内容" />
            {/* Tool selection cards */}
            <div className="wb-grid">
              {[
                { id: "text", label: "矢量文字", icon: Type },
                { id: "image", label: "图片处理", icon: ImageIcon },
                { id: "gcode", label: "已有G码", icon: FileCode },
                { id: "draw", label: "创作画板", icon: PenTool, jump: "/draw" },
              ].map((t) => {
                const Icon = t.icon;
                const active = !t.jump && activeTool === t.id;
                return (
                  <button
                    type="button"
                    key={t.id}
                    onClick={() => (t.jump ? onNavigate(t.jump) : setActiveTool(t.id))}
                    className={`hud-tool-card ${active ? "active" : ""}`}
                    aria-pressed={t.jump ? undefined : active}
                    title={t.jump ? "跳转到创作画板" : undefined}
                  >
                    <Icon size={18} className="tool-icon" aria-hidden="true" />
                    <span className="hud-tool-label">
                      {t.label}
                      {t.jump ? <ArrowUpRight size={12} className="hud-tool-jump-icon" aria-hidden="true" /> : null}
                    </span>
                  </button>
                );
              })}
            </div>

            <WorkbenchRecentTasks onRecall={handleRecallTask} disabled={busy} />

            {/* Tool specific parameters */}
            {activeTool === "text" && (
              <WorkbenchTextTool
                textContent={textContent}
                setTextContent={setTextContent}
                textBorder={textBorder}
                setTextBorder={setTextBorder}
                fontSizeMm={fontSizeMm}
                setFontSizeMm={setFontSizeMm}
                textStyle={textStyleEffective}
                setTextStyle={setTextStyle}
                engraveRoute={engraveRoute}
                setEngraveRoute={setEngraveRoute}
                engraveRouteSaving={engraveRouteSaving}
                engraveRouteReadOnly={engraveRouteReadOnly}
                textOrigin={textOrigin}
                setTextOrigin={setTextOrigin}
                textOriginReadOnly={textOriginReadOnly}
                fillSettings={fillSettings}
                updateFillSettings={handleFillSettingsChange}
                textUsesFill={textUsesFill}
                textIsCut={textIsCut}
                surfaceOnly={surfaceOnlyMaterial}
                materialApplied={materialApplied}
                materialLayer={materialLayer}
                saveFillToMaterial={saveFillToMaterial}
              />
            )}

            {activeTool === "image" && (
              <WorkbenchImageTool
                addLog={addLog}
                onNavigate={onNavigate}
                uploadedImagePath={uploadedImagePath}
                setUploadedImagePath={setUploadedImagePath}
                uploadedImageName={uploadedImageName}
                setUploadedImageName={setUploadedImageName}
                uploadedImageThumb={uploadedImageThumb}
                setUploadedImageThumb={setUploadedImageThumb}
                imageEngravingMode={imageEngravingMode}
                setImageEngravingMode={setImageEngravingMode}
                imageMode={imageMode}
                setImageMode={setImageMode}
                imageExtras={imageExtras}
                setImageExtra={setImageExtra}
                midtoneTouched={midtoneTouched}
                machineMidtoneGamma={recommendedMidtoneGamma}
                onChangeMidtone={handleChangeMidtone}
                onResetMidtone={handleResetMidtone}
                imageFields={imageFields}
                applyImageQualityPreset={applyImageQualityPreset}
                imageWidthMm={imageWidthMm}
                setImageWidthMm={setImageWidthMm}
                imageHeightMm={imageHeightMm}
                setImageHeightMm={setImageHeightMm}
                fillSettings={fillSettings}
                updateFillSettings={handleFillSettingsChange}
                maxWidthMm={maxWidthMm}
                maxHeightMm={maxHeightMm}
                uploadSeqRef={imageUploadSeqRef}
                ownerMountedRef={workbenchMountedRef}
              />
            )}

            {activeTool === "gcode" && (
              <WorkbenchGcodeTool
                addLog={addLog}
                uploadedGcodePath={uploadedGcodePath}
                setUploadedGcodePath={setUploadedGcodePath}
                uploadedGcodeName={uploadedGcodeName}
                setUploadedGcodeName={setUploadedGcodeName}
                uploadSeqRef={gcodeUploadSeqRef}
                ownerMountedRef={workbenchMountedRef}
              />
            )}
        </WbCard>

        <WorkbenchMaterialCard
          activeTool={activeTool}
          textStyle={textStyleEffective}
          imageEngravingMode={imageEngravingMode}
          materials={materials}
          selectedMaterial={selectedMaterial}
          setSelectedMaterial={setSelectedMaterial}
          selectedThickness={selectedThickness}
          setSelectedThickness={setSelectedThickness}
          availableThicknesses={availableThicknesses}
          powerPercent={powerPercent}
          recommendedFeedRate={recommendedFeedRate}
          recommendedPasses={recommendedPasses}
          hasRecommendation={hasRecommendation}
          paramSource={paramSource}
          recommendedMidtoneGamma={recommendedMidtoneGamma}
          setMaterialModalData={setMaterialModalData}
          setShowMaterialModal={setShowMaterialModal}
          customParams={customParams}
          setCustomParams={setCustomParams}
          customPower={customPower}
          setCustomPower={setCustomPower}
          customFeed={customFeed}
          setCustomFeed={setCustomFeed}
          customPasses={customPasses}
          setCustomPasses={setCustomPasses}
        />

        <WorkbenchMonitorCard
          onNavigate={onNavigate}
          previewUrl={previewUrl}
          previewStale={previewStale}
          currentWorkflow={currentWorkflow}
          dimensions={dimensions}
          sendProgress={sendProgress}
          gcodeText={gcodeText}
          canExportGcode={Boolean(gcodeText || currentWorkflow?.artifacts?.gcode_file)}
          gcodeLoading={gcodeLoading}
          timeEstimate={timeEstimate}
          fitNote={fitNote}
          routeNote={routeNote}
          fillNote={fillNote}
          busy={busy}
          framingBusy={framingBusy}
          canGenerate={activeTool !== "text" || Boolean(textContent.trim())}
          overlayStatus={overlayStatus}
          framingShape={framingShape}
          setFramingShape={handleFramingShapeChange}
          framingShapeReadOnly={!canEditProfiles}
          connectionForm={connectionForm}
          connectionStatus={connectionStatus}
          dryRunEnabled={dryRunStatus ? Boolean(dryRunStatus.enabled) : undefined}
          activeJobs={activeJobs}
          controllerOverride={controllerOverride}
          motionPayload={motionPayload}
          workArea={{ width_mm: maxWidthMm, height_mm: maxHeightMm }}
          addLog={addLog}
          adoptDerivedWorkflow={adoptDerivedWorkflow}
          handleGeneratePreview={handleGeneratePreview}
          handleConfirmSend={handleConfirmSend}
          handleResumeSend={handleResumeSend}
          handleFraming={handleFraming}
          handleExportGcode={handleExportGcode}
          handleCancelJob={handleCancelJob}
          handleEStop={handleEStop}
          pollSafetyNotice={pollSafetyNotice}
        />

        {activeTool !== "gcode" && (
          <WbCard id="feedback" className="hud-card ob-card" label="加工反馈">
            <FoldHeader
              id="wb-feedback"
              title="加工反馈"
              defaultOpen={Boolean(currentWorkflow?.workflow_id || currentWorkflow?.feedback_origin)}
              persist={false}
              autoExpandKey={
                currentWorkflow?.workflow_id
                  ? `${currentWorkflow.workflow_id}:${overlayStatus === "completed" ? "completed" : "ready"}`
                  : ""
              }
            />
            {!currentWorkflow?.workflow_id && (
              <p className="ob-sub wb-note">生成加工轨迹后，可在这里记录加工效果并获取调参建议。</p>
            )}
              {/* 数控中控台与实时调参反馈卡片 */}
              <FeedbackPanel workflowId={currentWorkflow?.workflow_id} origin={currentWorkflow?.feedback_origin}
                showHeading={false}
                disabled={busy || framingBusy || previewStale || ["running", "sending", "preparing", "awaiting_completion"].includes(overlayStatus)}
                onAdopt={(workflow) => adoptDerivedWorkflow(workflow, "调参预览")} />
          </WbCard>
        )}

      </WorkbenchCanvas>

      {/* 底部三标签遥测控制台抽屉 (ConsoleDrawer) */}
      <ConsoleDrawer
        logs={logs}
        onClear={() => setLogs([])}
        gcodeText={gcodeText}
        gcodeLineCount={gcodeLineCount}
        gcodeLoading={gcodeLoading}
        gcodeFileKey={
          currentWorkflow?.artifacts?.gcode_file
            ? `${currentWorkflow.workflow_id || ""}:${currentWorkflow.artifacts.gcode_file}`
            : ""
        }
        onRequestGcode={ensureGcodeText}
        currentLine={sendProgress?.sent || 0}
        totalLines={sendProgress?.total || 0}
        mcpStatus={effectiveMcpStatus}
        voiceStatus={voiceStatus}
        onOpenVoice={onOpenVoice}
      />

      {/* Material Modal */}
      <MaterialModal
        visible={showMaterialModal}
        initialData={materialModalData}
        connectedMachine={connectedMachine}
        onClose={() => setShowMaterialModal(false)}
        onSaved={loadMaterials}
        onDeleted={loadMaterials}
      />
    </div>
  );
}
