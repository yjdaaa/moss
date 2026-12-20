import { applyJobPoll, startJobPolling } from "../approvalJobMonitor.js";
import React, { useState, useEffect, useRef, useCallback } from "react";
import {
  Bookmark,
  Download,
  Upload,
  Grid,
  Send,
  Square,
  ArrowUpRight,
} from "lucide-react";
import { apiFetch, DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../api/client.js";
import { isReadOnlyReferenceClient } from "../authSession.js";
import { MaterialModal } from "../components/MaterialModal.jsx";
import { showAlert, showChoice, showConfirm } from "../appDialog.js";
import { exportFile, savedMessage } from "../saveFile.js";
import { FoldHeader } from "../components/FoldHeader.jsx";
import { CalibrationWizard } from "../components/CalibrationWizard.jsx";
import {
  markWizardStep,
  readWizardState,
  wizardMaterialKey,
  writeWizardState,
} from "../calibrationWizard.js";
import { estopTargetArgs, visibleEstopContext, withConnectedEstopTarget } from "../globalEstop.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../state/hardwareStatus.js";
import { usePageEmergencyStop } from "../usePageEstop.js";
import { notifyMaterialsUpdated, subscribeMaterialsUpdated } from "../materialSelectState.js";
import {
  DEFAULT_LASER_CLASS,
  MATERIAL_LAB_INTENT_EVENT,
  resolveMaterialLabSelection,
  resolveCellEditorValues,
  recentWorkflowToEditorState,
  isCellEditorDirty,
  resolveMatrixModeParams,
  matrixInputSignature,
  isMatrixStale,
  wizardPatternContextSignature,
  isWizardPatternStale,
  buildMatrixSendRequest,
  buildMatrixConfirmPrompt,
  buildMatrixPreviewPayload,
  estimateMatrixDimensionsMm,
  checkMatrixFitsWorkspace,
  matrixPollOutcome,
  matrixSendOutcome,
  unwrapImportedMaterialLibrary,
  isSurfaceKey,
  thicknessChipLabel,
  powerScaleToPercent,
  defaultLaserClassForMachine,
  normalizeLaserClass,
  takeMaterialLabIntent,
} from "../materialLabState.js";
import { findRegisteredMachine, linkCheckTarget } from "../linkCheck.js";
import {
  buildMachineMaterialClearPayload,
  buildMachineMaterialSetPayload,
  defaultSelectCellSaveTarget,
  machineMaterialModeLabel,
} from "../machineMaterials.js";
import {
  MACHINE_MOTION_EVENT,
  WORKSPACE_LIMITS_EVENT,
  backendTargetMatchesLocal,
  connectedTargetMismatch,
  connectionTargetKey,
  describeConnectedTargetKey,
  readWorkspaceLimitsStore,
  resolveSoftLimitSendWarning,
  resolveWorkspaceLimitsForTarget,
} from "../deviceConnection.js";
import { drawConnectionPayload, drawTargetLabel, drawTargetReady } from "../drawConnection.js";
import { runExclusive } from "../workbenchParams.js";
import {
  fillSettingsSignature,
  machineMotionPayload,
  readFillSettings,
  readMachineMotionStore,
  resolveMachineMotionForTarget,
  subscribeFillSettingsUpdated,
} from "../fillOptions.js";
import {
  MACHINE_PROFILE_EVENT,
  readFillSettingsWithMachineCalibration,
} from "../machineProfileSync.js";
import { readLocalSafe, writeLocalSafe } from "../components/material-lab/labStorage.js";
import { LabLibraryPanel } from "../components/material-lab/LabLibraryPanel.jsx";
import { LabParamsPanel } from "../components/material-lab/LabParamsPanel.jsx";
import { LabMatrixSettings } from "../components/material-lab/LabMatrixSettings.jsx";
import { LabConnectionBar } from "../components/material-lab/LabConnectionBar.jsx";
import { useDeviceConnection } from "../useDeviceConnection.js";
import { LabMatrixGrid } from "../components/material-lab/LabMatrixGrid.jsx";
import { MaterialSaveTargetModal } from "../components/material-lab/MaterialSaveTargetModal.jsx";

export function MaterialLabPage({
  onNavigate,
  connectionStatus = null,
  setConnectionStatus = null,
  onOpenConnection = null,
  dryRunStatus = null,
}) {
  const [materials, setMaterials] = useState({});
  const [sourcePath, setSourcePath] = useState("");
  const [searchQuery, setSearchQuery] = useState("");

  // Modal State
  const [showMaterialModal, setShowMaterialModal] = useState(false);
  const [materialModalData, setMaterialModalData] = useState(null);
  const [machinesStatus, setMachinesStatus] = useState(null);
  const [loadError, setLoadError] = useState("");
  const [machinesLoadError, setMachinesLoadError] = useState("");
  const [clearingMode, setClearingMode] = useState("");
  const [saveTargetPrompt, setSaveTargetPrompt] = useState(null);
  const saveTargetResolverRef = useRef(null);
  const mountedRef = useRef(true);

  const askSaveTarget = useCallback((promptConfig) => {
    if (saveTargetResolverRef.current) {
      saveTargetResolverRef.current(null);
      saveTargetResolverRef.current = null;
    }
    return new Promise((resolve) => {
      saveTargetResolverRef.current = resolve;
      setSaveTargetPrompt(promptConfig);
    });
  }, []);

  const finishSaveTarget = useCallback((choice) => {
    setSaveTargetPrompt(null);
    const resolve = saveTargetResolverRef.current;
    saveTargetResolverRef.current = null;
    resolve?.(choice);
  }, []);

  // Selected Material & Thickness & Mode
  const [selectedMaterial, setSelectedMaterial] = useState(() => readLocalSafe("laser-forge-mat", "椴木") || "椴木");
  const [selectedThickness, setSelectedThickness] = useState(() => readLocalSafe("laser-forge-thick", "3") || "3");
  const [activeMode, setActiveMode] = useState("raster"); // raster, outline, cut
  const [hasSavedCell, setHasSavedCell] = useState(true);

  const selectedMaterialRef = useRef(selectedMaterial);
  const selectedThicknessRef = useRef(selectedThickness);
  const activeModeRef = useRef(activeMode);
  selectedMaterialRef.current = selectedMaterial;
  selectedThicknessRef.current = selectedThickness;
  activeModeRef.current = activeMode;

  // Parameter editor state
  const [minPower, setMinPower] = useState(0);
  const [maxPower, setMaxPower] = useState(420);
  const [feedRate, setFeedRate] = useState(1800);
  const [travelRate, setTravelRate] = useState(3000);
  const [passes, setPasses] = useState(1);
  const [pixelSize, setPixelSize] = useState(0.1);
  const [threshold, setThreshold] = useState(-1);
  const [notes, setNotes] = useState("");
  const [entryTitle, setEntryTitle] = useState("");
  const [aliases, setAliases] = useState("");
  const [editorStatus, setEditorStatus] = useState("");
  const editorStatusTimerRef = useRef(null);
  const flashEditorStatus = useCallback((message, clearAfterMs = 0) => {
    if (editorStatusTimerRef.current) {
      clearTimeout(editorStatusTimerRef.current);
      editorStatusTimerRef.current = null;
    }
    setEditorStatus(message);
    if (clearAfterMs > 0) {
      editorStatusTimerRef.current = setTimeout(() => {
        editorStatusTimerRef.current = null;
        setEditorStatus("");
      }, clearAfterMs);
    }
  }, []);

  // Calibration Matrix & Device Connection State（与工作台共享连接配置）
  const [matrixMode, setMatrixMode] = useState("raster");
  const [matrixRows, setMatrixRows] = useState(5);
  const [matrixCols, setMatrixCols] = useState(5);
  const [matrixPowerMin, setMatrixPowerMin] = useState(100);
  const [matrixPowerMax, setMatrixPowerMax] = useState(600);
  const [matrixSpeedMin, setMatrixSpeedMin] = useState(500);
  const [matrixSpeedMax, setMatrixSpeedMax] = useState(2500);
  // 一次性跳转意图（如 AI 中心「综合测试卡」入口）：挂载时读取一次并清除，只预设测试类型，绝不自动生成或发送
  const [pendingLabIntent] = useState(() => takeMaterialLabIntent());
  // 2026-11-16 对齐 LightBurn：测试类型、两个轴的参数、线距 / 遍数区间与行列标注；r108 增加综合测试卡与激光器类型
  const [matrixTestType, setMatrixTestType] = useState(() => pendingLabIntent?.testType || "matrix");
  const [matrixLaserClass, setMatrixLaserClass] = useState(() =>
    pendingLabIntent?.laserClass ? normalizeLaserClass(pendingLabIntent.laserClass) : DEFAULT_LASER_CLASS,
  );
  const laserClassEditedRef = useRef(Boolean(pendingLabIntent?.laserClass));
  const [matrixXAxis, setMatrixXAxis] = useState("power");
  const [matrixYAxis, setMatrixYAxis] = useState("speed");
  const [matrixIntervalMin, setMatrixIntervalMin] = useState(0.08);
  const [matrixIntervalMax, setMatrixIntervalMax] = useState(0.16);
  const [matrixIntervalCount, setMatrixIntervalCount] = useState(9);
  const [matrixPassesMin, setMatrixPassesMin] = useState(1);
  const [matrixPassesMax, setMatrixPassesMax] = useState(3);
  const [matrixLabels, setMatrixLabels] = useState(true);
  const {
    connectionMode,
    networkHost: matrixHost,
    telnetPort,
    serialPort,
    baudrate,
  } = useDeviceConnection();
  const labConnectionForm = {
    connection_mode: connectionMode,
    port: serialPort,
    baudrate: String(baudrate),
    network_host: matrixHost,
    network_telnet_port: String(telnetPort),
  };
  const currentLabTarget = linkCheckTarget(labConnectionForm);
  const currentTargetKey = connectionTargetKey(labConnectionForm);
  const isCurrentTargetConnected = Boolean(
    connectionStatus?.connected
    && Boolean(currentLabTarget)
    && (
      !connectionStatus.targetKey
      || (Boolean(currentTargetKey) && backendTargetMatchesLocal(connectionStatus.targetKey, currentTargetKey))
    ),
  );
  const registeredMachine = isCurrentTargetConnected
    ? findRegisteredMachine(machinesStatus, currentLabTarget)
    : null;
  const connectedMachineForModal = registeredMachine && currentLabTarget
    ? { ...registeredMachine, target: currentLabTarget }
    : null;
  const prevLabTargetRef = useRef(currentLabTarget);
  const labConnectionFormRef = useRef(labConnectionForm);
  labConnectionFormRef.current = labConnectionForm;
  const connectionStatusRef = useRef(connectionStatus);
  connectionStatusRef.current = connectionStatus;
  const sendMatrixFlowRef = useRef(false);
  const [workspaceLimitsStore, setWorkspaceLimitsStore] = useState(() => readWorkspaceLimitsStore());
  const [machineMotionStore, setMachineMotionStore] = useState(() => readMachineMotionStore());
  const [fillSettings, setFillSettings] = useState(() =>
    readFillSettingsWithMachineCalibration(readFillSettings, labConnectionForm),
  );
  useEffect(() => {
    const onLimits = (e) => {
      if (e?.detail) setWorkspaceLimitsStore(e.detail);
    };
    const onMotion = (e) => {
      if (e?.detail) setMachineMotionStore(e.detail);
      else setMachineMotionStore(readMachineMotionStore());
    };
    const refreshFill = () => {
      setFillSettings(readFillSettingsWithMachineCalibration(readFillSettings, labConnectionFormRef.current));
    };
    const onProfile = () => {
      setWorkspaceLimitsStore(readWorkspaceLimitsStore());
      setMachineMotionStore(readMachineMotionStore());
      refreshFill();
    };
    const unsubscribeFill = subscribeFillSettingsUpdated(refreshFill);
    window.addEventListener(WORKSPACE_LIMITS_EVENT, onLimits);
    window.addEventListener(MACHINE_MOTION_EVENT, onMotion);
    window.addEventListener(MACHINE_PROFILE_EVENT, onProfile);
    return () => {
      unsubscribeFill();
      window.removeEventListener(WORKSPACE_LIMITS_EVENT, onLimits);
      window.removeEventListener(MACHINE_MOTION_EVENT, onMotion);
      window.removeEventListener(MACHINE_PROFILE_EVENT, onProfile);
    };
  }, []);
  useEffect(() => {
    setFillSettings(readFillSettingsWithMachineCalibration(readFillSettings, labConnectionFormRef.current));
  }, [currentTargetKey]);
  const effectiveWorkspaceLimits = resolveWorkspaceLimitsForTarget(workspaceLimitsStore, labConnectionForm);
  const labMachineMotion = resolveMachineMotionForTarget(machineMotionStore, labConnectionForm);
  const labMotionPayload = machineMotionPayload(fillSettings, labMachineMotion);
  const [matrixPreview, setMatrixPreview] = useState(null);
  const [matrixSignature, setMatrixSignature] = useState("");
  const [wizardContextSig, setWizardContextSig] = useState("");
  const [matrixId, setMatrixId] = useState("");
  const [selectedCellNum, setSelectedCellNum] = useState(null);
  const [matrixStatus, setMatrixStatus] = useState("");
  const [matrixBusy, setMatrixBusy] = useState(false);
  const [savingCell, setSavingCell] = useState(false);
  const savingCellRef = useRef(false);
  const [matrixSendState, setMatrixSendState] = useState(null); // {status, lines_sent, total_lines, error}
  const matrixPollRef = useRef(null);
  // 首次标定向导进度（r40）：存本机，跟材料的步骤按“材料|厚度”分开
  const [wizard, setWizard] = useState(() => readWizardState());
  const updateWizard = (next) => {
    setWizard(next);
    writeWizardState(next);
  };

  const labWorkAreaSig = `${effectiveWorkspaceLimits.x_travel_mm}x${effectiveWorkspaceLimits.y_travel_mm}`;
  const labMotionSig = JSON.stringify(labMotionPayload);
  const labFillSig = fillSettingsSignature(fillSettings);
  const currentWizardContextSig = wizardPatternContextSignature({
    workArea: labWorkAreaSig,
    motionSig: labMotionSig,
    fillSig: labFillSig,
    targetKey: currentTargetKey,
  });
  const currentMatrixSig = matrixInputSignature({
    material: selectedMaterial,
    thickness: selectedThickness,
    mode: matrixMode,
    rows: matrixRows,
    cols: matrixCols,
    powerMin: matrixPowerMin,
    powerMax: matrixPowerMax,
    speedMin: matrixSpeedMin,
    speedMax: matrixSpeedMax,
    testType: matrixTestType,
    xAxis: matrixXAxis,
    yAxis: matrixYAxis,
    intervalMin: matrixIntervalMin,
    intervalMax: matrixIntervalMax,
    intervalCount: matrixIntervalCount,
    passesMin: matrixPassesMin,
    passesMax: matrixPassesMax,
    labels: matrixLabels,
    laserClass: matrixLaserClass,
    workArea: labWorkAreaSig,
    motionSig: labMotionSig,
    fillSig: labFillSig,
    targetKey: currentTargetKey,
  });
  // 向导测试图案不受矩阵功率/速度输入框影响，但须与材料、厚度及当前机器幅面 / 运动 / 填充 / 目标严格一致
  const wizardPatternStale = isWizardPatternStale({
    pattern: matrixPreview,
    material: selectedMaterial,
    thickness: selectedThickness,
    savedContextSig: wizardContextSig,
    currentContextSig: currentWizardContextSig,
  });
  const matrixStale =
    Boolean(matrixId) &&
    (matrixPreview?.wizard_pattern ? wizardPatternStale : isMatrixStale(matrixSignature, currentMatrixSig));
  const matrixStaleRef = useRef(matrixStale);
  matrixStaleRef.current = matrixStale;
  const matrixIdRef = useRef(matrixId);
  matrixIdRef.current = matrixId;
  const bootstrapSeqRef = useRef(0);

  const applyEditorState = useCallback((allMats, matName, thickKey, mode) => {
    const resolved = resolveCellEditorValues(allMats, matName, thickKey, mode);
    setMinPower(resolved.minPower);
    setMaxPower(resolved.maxPower);
    setFeedRate(resolved.feedRate);
    setTravelRate(resolved.travelRate);
    setPasses(resolved.passes);
    setPixelSize(resolved.pixelSize);
    setThreshold(resolved.threshold);
    setNotes(resolved.notes);
    setEntryTitle(resolved.title || "");
    setAliases(resolved.aliases);
    setHasSavedCell(resolved.hasSavedCell);
  }, []);

  const loadBootstrap = useCallback(async (preferred = {}) => {
    if (preferred.material !== undefined) {
      selectedMaterialRef.current = preferred.material;
    }
    if (preferred.thickness !== undefined) {
      selectedThicknessRef.current = preferred.thickness;
    }
    if (preferred.mode !== undefined) {
      activeModeRef.current = preferred.mode;
    }
    const seq = ++bootstrapSeqRef.current;
    const res = await getJson("/v1/material-lab/bootstrap", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
    if (!mountedRef.current || seq !== bootstrapSeqRef.current) return;
    if (res.ok && res.data?.success) {
      setLoadError("");
      const result = res.data.result || {};
      setSourcePath(result.source_path || "");
      const mats = result.materials?.materials || {};
      setMaterials(mats);

      const targetMat = preferred.material ?? selectedMaterialRef.current;
      const targetThick = preferred.thickness ?? selectedThicknessRef.current;
      const sel = resolveMaterialLabSelection(mats, targetMat, targetThick);
      const rawMode = preferred.mode ?? activeModeRef.current;
      const targetMode = isSurfaceKey(sel.thickness) && rawMode === "cut" ? "raster" : rawMode;
      setSelectedMaterial(sel.material);
      setSelectedThickness(sel.thickness);
      if (targetMode !== activeModeRef.current) {
        setActiveMode(targetMode);
      }
      if (isSurfaceKey(sel.thickness)) {
        setMatrixMode((prev) => (prev === "cut" ? "raster" : prev));
      }
      applyEditorState(mats, sel.material, sel.thickness, targetMode);
    } else {
      setLoadError(`材料库读取失败：${res.data?.result || `HTTP ${res.status || 0}`}`);
    }
  }, [applyEditorState]);

  const refreshMachines = useCallback(async () => {
    const res = await getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
    if (!mountedRef.current) return null;
    if (res.ok && res.data?.success) {
      setMachinesLoadError("");
      setMachinesStatus(res.data.result);
      return res.data.result;
    }
    setMachinesLoadError(`读取机器档案失败：${res.data?.result || `HTTP ${res.status || 0}`}（仍可查看通用材料库）`);
    return null;
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    void loadBootstrap();
    const unsubscribeMaterials = subscribeMaterialsUpdated(() => {
      void loadBootstrap();
      void refreshMachines();
    });
    return () => {
      mountedRef.current = false;
      matrixPollRef.current?.();
      if (editorStatusTimerRef.current) {
        clearTimeout(editorStatusTimerRef.current);
        editorStatusTimerRef.current = null;
      }
      if (saveTargetResolverRef.current) {
        saveTargetResolverRef.current(null);
        saveTargetResolverRef.current = null;
      }
      unsubscribeMaterials();
    };
  }, [loadBootstrap, refreshMachines]);

  // 顶栏常驻急停与本页「停止测试」共用：在途发送先按 calibration_id 停，若刚发完最后一行仍在缓冲执行则按本页设备目标补发 0x18；
  // 不提前终止状态轮询、不伪造 cancelled，等后端落定真实终态后再解锁按钮
  const isMatrixRunning =
    matrixSendState?.status === "pending"
    || matrixSendState?.status === "preparing"
    || matrixSendState?.status === "sending"
    || matrixSendState?.status === "running";
  const handleStopMatrix = usePageEmergencyStop(
    () => withConnectedEstopTarget(
      visibleEstopContext(
        isMatrixRunning ? matrixId : "",
        estopTargetArgs({
          connection_mode: connectionMode,
          port: serialPort,
          baudrate,
          network_host: matrixHost,
          network_telnet_port: telnetPort,
        }),
        matrixSendState?.target,
      ),
      connectionStatus,
    ),
    (outcome) => {
      const msg = outcome.kind === "sent"
        ? `${outcome.message || "急停 0x18 已发送"}。软件急停不代表物理停机，请现场核实机器状态；必要时按实体急停。`
        : `${outcome.message || "急停发送失败"}。请立即按控制器实体急停按钮！`;
      setMatrixStatus(msg);
      void showAlert(msg, {
        title: outcome.kind === "sent" ? "已发送急停 0x18" : "急停未确认",
        tone: outcome.kind === "sent" ? "warning" : "error",
      });
    },
  );

  // 读取当前连接机器在机器名册里的激光器类型与机器材料实测表（仅当目标已连接时同步，未连回到默认）
  useEffect(() => {
    if (prevLabTargetRef.current !== currentLabTarget) {
      prevLabTargetRef.current = currentLabTarget;
      laserClassEditedRef.current = false;
    }
    if (!isCurrentTargetConnected) {
      setMachinesLoadError("");
      if (!laserClassEditedRef.current) {
        setMatrixLaserClass("diode_low");
      }
      return undefined;
    }
    let alive = true;
    void getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS })
      .then((res) => {
        if (!alive) return;
        if (!res.ok || !res.data?.success) {
          setMachinesLoadError(`读取机器档案失败：${res.data?.result || `HTTP ${res.status || 0}`}（仍可查看通用材料库）`);
          return;
        }
        setMachinesLoadError("");
        setMachinesStatus(res.data.result);
        if (!laserClassEditedRef.current) {
          setMatrixLaserClass(defaultLaserClassForMachine(res.data.result, currentLabTarget));
        }
      });
    return () => {
      alive = false;
    };
  }, [currentLabTarget, isCurrentTargetConnected, connectionStatus?.connected, connectionStatus?.targetKey]);

  // 页面已在材料实验室时，响应跨页一次性跳转意图；挂载携带意图时顺带滚动到校准矩阵卡
  useEffect(() => {
    if (pendingLabIntent?.testType === "card") {
      try {
        document.getElementById("lab-matrix-card")?.scrollIntoView({ behavior: "smooth", block: "start" });
      } catch {
        // 滚动失败不影响选中
      }
    }
    const onLabIntent = (event) => {
      const fromStorage = takeMaterialLabIntent();
      const intent = event?.detail?.testType ? event.detail : fromStorage;
      if (!intent?.testType) return;
      if (intent.testType === "card" || intent.testType === "interval") {
        setActiveMode("raster");
        setMatrixMode("raster");
      }
      setMatrixTestType(intent.testType);
      if (intent.laserClass) {
        laserClassEditedRef.current = true;
        setMatrixLaserClass(normalizeLaserClass(intent.laserClass));
      }
      if (intent.testType === "card") {
        try {
          document.getElementById("lab-matrix-card")?.scrollIntoView({ behavior: "smooth", block: "start" });
        } catch {
          // 滚动失败不影响选中
        }
      }
    };
    window.addEventListener(MATERIAL_LAB_INTENT_EVENT, onLabIntent);
    return () => window.removeEventListener(MATERIAL_LAB_INTENT_EVENT, onLabIntent);
  }, [pendingLabIntent]);

  // 手机连接电脑或局域网浏览器访问时材料与校准结果只读（后端同样拒绝）：修改类按钮不显示，参数只能查看
  const readOnly = isReadOnlyReferenceClient();

  const handleChangeLaserClass = (nextValue) => {
    const nextClass = normalizeLaserClass(nextValue);
    laserClassEditedRef.current = true;
    setMatrixLaserClass(nextClass);
    if (readOnly || !isCurrentTargetConnected || !currentLabTarget) return;
    void postJson("/api/machines", {
      action: "set_laser_class",
      target: currentLabTarget,
      laser_class: nextClass,
    }).then((res) => {
      if (!mountedRef.current) return;
      if (res.ok && res.data?.success) {
        setMachinesLoadError("");
        return;
      }
      if (res.status === 404 || res.data?.detail?.error_code === "machine_not_registered") {
        // 机器尚未登记进名册时仅用于本次请求，不报错打扰
        return;
      }
      setMachinesLoadError(`激光器类型保存失败（仅本次生效）：${res.data?.result || `HTTP ${res.status || 0}`}`);
    });
  };

  const isParamsDirty = isCellEditorDirty(materials, selectedMaterial, selectedThickness, activeMode, {
    maxPower,
    feedRate,
    passes,
    pixelSize,
    aliases,
    entryTitle,
    notes,
  });
  const handleResetParams = useCallback(() => {
    applyEditorState(materials, selectedMaterial, selectedThickness, activeMode);
  }, [applyEditorState, materials, selectedMaterial, selectedThickness, activeMode]);

  const handleSelectMaterialAndThick = (matName, thickKey) => {
    const nextMode = isSurfaceKey(thickKey) && activeMode === "cut" ? "raster" : activeMode;
    setSelectedMaterial(matName);
    setSelectedThickness(thickKey);
    if (nextMode !== activeMode) setActiveMode(nextMode);
    if (isSurfaceKey(thickKey) && matrixMode === "cut") changeMatrixMode("raster");
    writeLocalSafe("laser-forge-mat", matName);
    writeLocalSafe("laser-forge-thick", thickKey);
    applyEditorState(materials, matName, thickKey, nextMode);
  };

  // 切换标定模式：线距只对光栅填充有意义，离开光栅时把线距测试 / 线距轴换回默认
  const changeMatrixMode = (mode) => {
    setMatrixMode(mode);
    if (mode !== "raster") {
      setMatrixTestType("matrix");
      setMatrixXAxis((axis) => (axis === "interval" ? (matrixYAxis === "power" ? "speed" : "power") : axis));
      setMatrixYAxis((axis) => (axis === "interval" ? (matrixXAxis === "speed" ? "power" : "speed") : axis));
    }
  };

  const handleModeChange = (mode) => {
    setActiveMode(mode);
    changeMatrixMode(mode);
    applyEditorState(materials, selectedMaterial, selectedThickness, mode);
  };

  const handleApplyToWorkbench = () => {
    if (selectedMaterial) {
      writeLocalSafe("laser-forge-mat", selectedMaterial);
    }
    if (selectedThickness) {
      writeLocalSafe("laser-forge-thick", selectedThickness);
    }
    onNavigate?.("/");
  };

  // 清除当前机器某用途的实测材料参数，回到通用推荐（r111）
  const handleClearMachineParam = async (mode) => {
    if (readOnly || clearingMode || !registeredMachine || !currentLabTarget || !selectedMaterial || !selectedThickness) {
      return;
    }
    const modeLabel = machineMaterialModeLabel(mode);
    const thickLabel = thicknessChipLabel(selectedThickness);
    const machineLabel = registeredMachine.display_name || currentLabTarget;
    const confirmed = await showConfirm(
      `确定清除「${selectedMaterial} · ${thickLabel} · ${modeLabel}」在这台机器（${machineLabel}）上的实测值吗？\n\n清除后回到通用推荐。`,
      {
        title: "清除实测值",
        tone: "warning",
        danger: true,
        confirmText: "清除实测值",
        cancelText: "取消",
      },
    );
    if (!confirmed) return;

    const built = buildMachineMaterialClearPayload({
      target: currentLabTarget,
      material: selectedMaterial,
      thickness: selectedThickness,
      mode,
    });
    if (built.error) {
      flashEditorStatus(`清除失败: ${built.error}`);
      return;
    }

    setClearingMode(mode);
    flashEditorStatus("正在清除实测值...");
    try {
      const res = await postJson("/api/machines", built.payload);
      if (res.ok && res.data?.success) {
        if (Array.isArray(res.data.result?.machines)) {
          setMachinesStatus({ machines: res.data.result.machines });
        } else {
          await refreshMachines();
        }
        notifyMaterialsUpdated();
        flashEditorStatus("已清除实测值，已回到通用推荐", 3000);
      } else {
        flashEditorStatus(`清除失败: ${res.data?.result || "未知错误"}`);
      }
    } catch (e) {
      flashEditorStatus(`清除异常: ${e.message}`);
    } finally {
      if (mountedRef.current) setClearingMode("");
    }
  };

  // Save current parameter cell
  // toSurface=true：存为不分厚度的“表面通用”条目（LightBurn No thickness 条目，只存雕刻参数）
  const handleSaveParams = async (toSurface = false) => {
    const trimmedMat = String(selectedMaterial || "").trim();
    const surface = toSurface === true || isSurfaceKey(selectedThickness);
    const thickNum = Number(selectedThickness);
    if (!trimmedMat) {
      flashEditorStatus("保存失败: 请先新建或选择材料");
      return;
    }
    if (surface && activeMode === "cut") {
      flashEditorStatus("保存失败: 表面通用条目只存雕刻参数，切割请按真实厚度保存");
      return;
    }
    if (!surface && (!Number.isFinite(thickNum) || thickNum <= 0)) {
      flashEditorStatus("保存失败: 厚度必须大于 0");
      return;
    }
    const maxP = Number(maxPower);
    if (!Number.isFinite(maxP) || maxP < 0 || maxP > 1000) {
      flashEditorStatus("保存失败: 最大激光功率须在 0 ~ 100% 之间");
      return;
    }
    const feedNum = Number(feedRate);
    if (!Number.isFinite(feedNum) || feedNum < 1) {
      flashEditorStatus("保存失败: 加工进给速度须至少为 1 mm/min");
      return;
    }
    const passesNum = Number(passes);
    if (!Number.isInteger(passesNum) || passesNum < 1 || passesNum > 5) {
      flashEditorStatus("保存失败: 加工遍数须为 1 ~ 5 的整数");
      return;
    }
    const pixNum = Number(pixelSize);
    if (activeMode === "raster" && (!Number.isFinite(pixNum) || pixNum <= 0)) {
      flashEditorStatus("保存失败: 线距 / 点距须大于 0 mm");
      return;
    }
    const safeMinP = Number.isFinite(Number(minPower))
      ? Math.max(0, Math.min(Math.round(Number(minPower)), Math.round(maxP)))
      : 0;

    // r111：连着已登记机器时，保存前必须明确选“只改这台机器”或“改通用推荐”（默认不预选）
    if (registeredMachine && currentLabTarget) {
      const machineLabel = registeredMachine.display_name || currentLabTarget;
      const thickLabel = surface ? "表面通用" : `${thickNum} mm`;
      const modeLabel = machineMaterialModeLabel(activeMode);
      const saveTarget = await askSaveTarget({
        title: "选择要修改哪一份参数",
        subtitle: `「${trimmedMat} · ${thickLabel} · ${modeLabel}」：功率 ${powerScaleToPercent(maxP)}% · 速度 ${Math.round(feedNum)} mm/min · ${passesNum} 遍`,
        defaultChoice: "",
        confirmText: "确认保存",
        options: [
          {
            value: "machine",
            title: `只改这台机器（${machineLabel}）`,
            detail: "只保存功率、速度、遍数与线距到这台机器，不动通用推荐（别名、标题和备注属于通用材料库）",
          },
          {
            value: "library",
            title: "改通用推荐",
            detail: "写入通用材料库，其他机器在没有实测值时也会用它",
          },
        ],
      });
      if (!saveTarget) return;
      if (saveTarget === "machine") {
        const built = buildMachineMaterialSetPayload({
          target: currentLabTarget,
          material: trimmedMat,
          thickness: surface ? "surface" : String(thickNum),
          mode: activeMode,
          laserMaxPower: Math.round(maxP),
          feedRate: feedNum,
          passes: passesNum,
          lineIntervalMm: activeMode === "raster" && Number.isFinite(pixNum) && pixNum > 0 ? pixNum : null,
          source: "manual",
        });
        if (built.error) {
          flashEditorStatus(`保存失败: ${built.error}`);
          return;
        }
        flashEditorStatus("正在保存到这台机器...");
        try {
          const res = await postJson("/api/machines", built.payload);
          if (res.ok && res.data?.success) {
            if (Array.isArray(res.data.result?.machines)) {
              setMachinesStatus({ machines: res.data.result.machines });
            } else {
              await refreshMachines();
            }
            notifyMaterialsUpdated();
            flashEditorStatus(`已保存到这台机器（${machineLabel}）！`, 3000);
          } else {
            flashEditorStatus(`保存失败: ${res.data?.result || "未知错误"}`);
          }
        } catch (e) {
          flashEditorStatus(`保存异常: ${e.message}`);
        }
        return;
      }
    }

    flashEditorStatus("正在保存...");
    const payload = {
      action: "save",
      material: trimmedMat,
      ...(surface ? { surface: true } : { thickness_mm: thickNum }),
      title: entryTitle.trim(),
      laser_mode: activeMode === "cut" ? "cut" : "engrave",
      engraving_mode: activeMode === "cut" ? "" : activeMode,
      laser_min_power: safeMinP,
      laser_max_power: Math.round(maxP),
      feed_rate: feedNum,
      travel_rate: Number(travelRate),
      passes: passesNum,
      pixel_size_mm: Number.isFinite(pixNum) && pixNum > 0 ? pixNum : 0.1,
      threshold: Number(threshold),
      notes: notes.trim(),
      aliases: aliases.split(/[,，\s]+/).map((s) => s.trim()).filter(Boolean),
    };

    try {
      const res = await postJson("/api/material-lab/manage", payload);
      if (res.ok && res.data?.success) {
        flashEditorStatus(surface ? "参数已成功保存为表面通用条目！" : "参数已成功保存！", 3000);
        notifyMaterialsUpdated();
        await loadBootstrap({
          material: trimmedMat,
          thickness: surface ? "surface" : String(thickNum),
          mode: activeMode,
        });
      } else {
        flashEditorStatus(`保存失败: ${res.data?.result || "未知错误"}`);
      }
    } catch (e) {
      flashEditorStatus(`保存异常: ${e.message}`);
    }
  };

  // Delete current thickness (only when material has multiple thicknesses)
  const handleDeleteCurrentThickness = async () => {
    if (!selectedMaterial || !selectedThickness) return;
    const surface = isSurfaceKey(selectedThickness);
    const thicknessLabel = thicknessChipLabel(selectedThickness);
    const confirmed = await showConfirm(
      `确定删除「${selectedMaterial}」的 ${thicknessLabel} ${surface ? "条目" : "厚度规格"}及其下的全部参数吗？`,
      {
        title: "删除当前厚度",
        tone: "warning",
        danger: true,
        confirmText: "删除厚度",
      },
    );
    if (!confirmed) return;

    flashEditorStatus("正在删除厚度...");
    try {
      const res = await postJson("/api/material-lab/manage", {
        action: "delete",
        material: selectedMaterial,
        ...(surface ? { surface: true } : { thickness_mm: Number(selectedThickness) }),
        confirmed: true,
      });
      if (res.ok && res.data?.success) {
        flashEditorStatus(`已移除 ${thicknessLabel}`, 3000);
        notifyMaterialsUpdated();
        await loadBootstrap({ material: selectedMaterial, mode: activeMode });
      } else {
        flashEditorStatus(`删除失败: ${res.data?.result || "未知错误"}`);
      }
    } catch (e) {
      flashEditorStatus(`删除异常: ${e.message}`);
    }
  };

  // Save from Recent workflow
  const handleSaveRecent = async () => {
    flashEditorStatus("正在拉取最近加工参数...");
    try {
      const res = await postJson("/api/material-lab/recent", {});
      if (res.ok && res.data?.success) {
        const next = recentWorkflowToEditorState(res.data.result, {
          materials,
          fallbackMaterial: selectedMaterial,
          fallbackThickness: selectedThickness,
        });
        setSelectedMaterial(next.material);
        setSelectedThickness(next.thickness);
        setActiveMode(next.mode);
        changeMatrixMode(next.mode);
        setAliases(next.aliases);
        setEntryTitle(next.entryTitle);
        setNotes(next.notes);
        setHasSavedCell(next.hasSavedCell);
        if (next.params) {
          setMinPower(next.params.minPower);
          setMaxPower(next.params.maxPower);
          setFeedRate(next.params.feedRate);
          setTravelRate(next.params.travelRate);
          setPasses(next.params.passes);
          setPixelSize(next.params.pixelSize);
          setThreshold(next.params.threshold);
        }
        flashEditorStatus("已提取最近工作流真实参数（点下方保存即可入库）", 4000);
      } else {
        flashEditorStatus(res.data?.result || "最近无可用参数");
      }
    } catch (e) {
      flashEditorStatus(`套用异常: ${e.message}`);
    }
  };

  // Export JSON
  const handleExport = async () => {
    try {
      const res = await getJson("/api/material-lab/export");
      if (res.ok && res.data?.success) {
        const blob = new Blob([JSON.stringify(res.data.result?.library || {}, null, 2)], { type: "application/json" });
        const saved = await exportFile(blob, "lasergrbl_materials.json", "材料库 ");
        // 桌面端由 exportFile 弹出带“打开所在文件夹”的完成提示；浏览器里由浏览器下载提示
        if (!saved.path && !saved.cancelled) {
          showAlert("材料库已导出（见浏览器下载）", { title: "导出完成", tone: "success" });
        }
      } else {
        showAlert(res.data?.result || "读取材料库失败", { title: "导出失败", tone: "error" });
      }
    } catch (e) {
      showAlert(e.message, { title: "导出异常", tone: "error" });
    }
  };

  // Import JSON（清空 input 允许重复选同文件，支持合并导入或确认后整库替换）
  const handleImportFile = async (e) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    const reader = new FileReader();
    reader.onload = async () => {
      try {
        const rawJson = JSON.parse(String(reader.result || ""));
        const unwrapped = unwrapImportedMaterialLibrary(rawJson);
        if (unwrapped.error) {
          showAlert(unwrapped.error, { title: "导入失败", tone: "error" });
          return;
        }
        const choice = await showChoice(
          `文件「${file.name}」共包含 ${unwrapped.materialCount} 种材料。\n\n• 合并到现有库：新增或更新同名参数，保留当前库中其他材料（推荐）\n• 替换整个库：清空当前材料库，仅保留导入文件中的材料`,
          {
            title: "选择材料库导入方式",
            tone: "info",
            confirmText: "合并到现有库（推荐）",
            cancelText: "替换整个库",
          },
        );
        if (choice === "dismiss") return;

        let importMode = "merge";
        if (choice === "cancel") {
          const confirmedReplace = await showConfirm(
            `确定用「${file.name}」替换整个材料库吗？当前库中未包含在该文件里的自定义材料将被清空。`,
            {
              title: "确认替换整个材料库",
              tone: "warning",
              danger: true,
              confirmText: "确认替换",
              cancelText: "取消",
            },
          );
          if (!confirmedReplace) return;
          importMode = "replace";
        }

        const res = await postJson("/api/material-lab/manage", {
          action: "import",
          import_mode: importMode,
          library_json: unwrapped.library,
        });
        if (res.ok && res.data?.success) {
          notifyMaterialsUpdated();
          await loadBootstrap();
          showAlert(
            importMode === "merge"
              ? `材料库已成功合并导入（共合入 ${unwrapped.materialCount} 种材料）。`
              : "材料库已整库替换并刷新。",
            { title: "导入成功", tone: "success" },
          );
        } else {
          showAlert(res.data?.result || "参数或材料安全校验未通过", { title: "导入失败", tone: "error" });
        }
      } catch (err) {
        showAlert(err.message, { title: "导入解析异常", tone: "error" });
      }
    };
    reader.onerror = () => {
      showAlert("读取本地 JSON 文件失败", { title: "导入失败", tone: "error" });
    };
    reader.readAsText(file);
  };

  // Generate Matrix Preview
  const handleGenerateMatrix = async () => {
    if (!selectedMaterial) {
      showAlert("请先选择或新建一种材料", { title: "缺少材料", tone: "warning" });
      return;
    }
    const modeInfo = resolveMatrixModeParams(matrixMode);
    const sigSnapshot = currentMatrixSig;
    const numericThickness = Object.keys(materials[selectedMaterial]?.thicknesses || {})
      .map(Number)
      .find((value) => Number.isFinite(value) && value > 0);
    const built = buildMatrixPreviewPayload({
      material: selectedMaterial,
      thickness: selectedThickness,
      fallbackThickness: numericThickness || 3,
      mode: matrixMode,
      testType: matrixTestType,
      rows: matrixRows,
      cols: matrixCols,
      powerMin: matrixPowerMin,
      powerMax: matrixPowerMax,
      speedMin: matrixSpeedMin,
      speedMax: matrixSpeedMax,
      xAxis: matrixXAxis,
      yAxis: matrixYAxis,
      intervalMin: matrixIntervalMin,
      intervalMax: matrixIntervalMax,
      intervalCount: matrixIntervalCount,
      passesMin: matrixPassesMin,
      passesMax: matrixPassesMax,
      labels: matrixLabels,
      laserClass: matrixLaserClass,
    });
    if (built.error) {
      setMatrixStatus(`生成失败: ${built.error}`);
      return;
    }
    const estimatedDims = estimateMatrixDimensionsMm({
      testType: matrixTestType,
      rows: matrixRows,
      cols: matrixCols,
      intervalCount: matrixIntervalCount,
      yAxis: matrixYAxis,
      speedMax: matrixSpeedMax,
      powerMax: matrixPowerMax,
      intervalMax: matrixIntervalMax,
      passesMax: matrixPassesMax,
      labels: matrixLabels,
    });
    const fitCheck = checkMatrixFitsWorkspace(estimatedDims, effectiveWorkspaceLimits, {
      testType: matrixTestType,
    });
    if (!fitCheck.ok) {
      setMatrixStatus(`生成失败: ${fitCheck.error}`);
      void showAlert(fitCheck.error, {
        title: matrixTestType === "card" ? "综合测试卡超出当前行程" : "矩阵超出当前行程",
        tone: "warning",
      });
      return;
    }
    const payload = {
      ...built.payload,
      work_area_width_mm: effectiveWorkspaceLimits.x_travel_mm,
      work_area_height_mm: effectiveWorkspaceLimits.y_travel_mm,
      ...(isCurrentTargetConnected ? drawConnectionPayload(labConnectionForm) : {}),
      ...labMotionPayload,
    };
    const testLabel =
      matrixTestType === "interval"
        ? "线距测试"
        : matrixTestType === "card"
          ? "综合测试卡"
          : `「${modeInfo.label}」标定矩阵`;
    setMatrixBusy(true);
    setMatrixStatus(`正在生成${testLabel} G-code 与预览...`);

    try {
      const res = await postJson("/api/material-lab/preview", payload);
      setMatrixBusy(false);
      if (res.ok && res.data?.success && res.data.result?.calibration_id) {
        const resData = res.data.result;
        matrixPollRef.current?.();
        matrixPollRef.current = null;
        setMatrixId(resData.calibration_id);
        setMatrixPreview(resData);
        setMatrixSignature(sigSnapshot);
        setWizardContextSig("");
        setSelectedCellNum(null);
        setMatrixSendState(null);
        const est = resData.time_estimate?.estimated_minutes;
        const sizeStr = resData.width_mm && resData.height_mm
          ? `，外框 ${Number(resData.width_mm).toFixed(0)}×${Number(resData.height_mm).toFixed(0)} mm`
          : "";
        const warnList = Array.isArray(resData.warnings)
          ? resData.warnings.filter((w) => typeof w === "string" && w.trim())
          : [];
        const warnStr = warnList.length > 0 ? `；⚠️ ${warnList.join("；")}` : "";
        const generatedLabel =
          resData.test_type === "interval"
            ? "线距测试"
            : resData.test_type === "card"
              ? "综合测试卡"
              : `${modeInfo.label}矩阵`;
        setMatrixStatus(
          `${generatedLabel}已生成（${resData.cell_count || 0} 格${sizeStr}${typeof est === "number" ? `，约 ${est.toFixed(1)} 分钟` : ""}）；发送实机测试后点选最佳格${warnStr}`,
        );
      } else if (res.ok && res.data?.success) {
        setMatrixStatus("生成失败：服务端未返回标定编号，请重启或更新 MOSS");
      } else {
        setMatrixStatus(`生成失败: ${res.data?.result || "校验未通过"}`);
      }
    } catch (e) {
      setMatrixBusy(false);
      setMatrixStatus(`矩阵生成网络异常: ${e.message}`);
    }
  };

  // Export generated calibration matrix G-code
  const handleExportMatrixGcode = async () => {
    const gcodeFile = matrixPreview?.gcode_file || matrixPreview?.artifacts?.gcode_file;
    const url = matrixPreview?.web?.gcode_download_url || (gcodeFile ? `/preview?path=${encodeURIComponent(gcodeFile)}&download=1` : "");
    if (!url) return;
    try {
      const response = await apiFetch(url);
      if (!response.ok) {
        throw new Error(`读取标定刀路失败（HTTP ${response.status}）`);
      }
      const blob = await response.blob();
      const saved = await exportFile(blob, gcodeFile || `${matrixId || "calibration"}.gcode`, "标定矩阵 G-code ");
      setMatrixStatus(savedMessage("标定矩阵 G-code ", saved));
    } catch (e) {
      showAlert(e.message, { title: "导出标定 G-code 失败", tone: "error" });
    }
  };

  // Send Matrix to Controller（runExclusive 防双击重入，确认前后校验通道失配与外部设备忙碌）
  const blockIfMatrixDeviceUnavailable = () => {
    const liveForm = labConnectionFormRef.current;
    const liveStatus = connectionStatusRef.current;
    const elsewhereKey = connectedTargetMismatch(liveStatus, liveForm);
    if (elsewhereKey) {
      const { modeLabel, targetText } = describeConnectedTargetKey(elsewhereKey);
      const selected = drawTargetReady(liveForm) ? drawTargetLabel(liveForm) : "未填写完整的通道";
      const msg = `当前连着的是${modeLabel} ${targetText}，但所选通道是 ${selected}。请在连接面板切回已连接的通道，或先连接所选通道后再试。`;
      setMatrixStatus(msg);
      showAlert(msg, { title: "发送失败 · 所选通道未连接", tone: "warning" });
      return true;
    }
    if (isExternalMachineBusy(liveStatus, Boolean(matrixPollRef.current))) {
      const reason = externalMachineBusyReason(liveStatus);
      setMatrixStatus(reason);
      showAlert(reason, { title: "激光机正在运行", tone: "warning" });
      return true;
    }
    return false;
  };

  const handleSendMatrix = async () => {
    if (matrixBusy) return undefined;
    return runExclusive(sendMatrixFlowRef, async () => {
    if (matrixBusy) return;
    if (matrixStale) {
      showAlert("矩阵参数或目标材料已修改，请先点击【生成矩阵】更新刀路后再发送。", {
        title: "标定矩阵已过期",
        tone: "warning",
      });
      return;
    }
    const built = buildMatrixSendRequest({
      calibrationId: matrixId,
      connectionMode,
      networkHost: matrixHost,
      telnetPort,
      serialPort,
      baudrate,
    });
    if (built.error) {
      showAlert(built.error, { title: "缺少发送条件", tone: "warning" });
      return;
    }
    if (blockIfMatrixDeviceUnavailable()) return;
    const expectedTargetKey = connectionTargetKey(labConnectionFormRef.current);

    const safetyWarning = resolveSoftLimitSendWarning(labConnectionForm, undefined, connectionStatus);
    const prompt = buildMatrixConfirmPrompt({
      preview: matrixPreview,
      material: matrixPreview?.wizard_pattern ? matrixPreview.material || selectedMaterial : selectedMaterial,
      thickness: matrixPreview?.wizard_pattern
        ? String(matrixPreview.thickness_mm ?? selectedThickness)
        : selectedThickness,
      mode: matrixPreview?.wizard_pattern ? (matrixPreview.laser_mode === "cut" ? "cut" : "raster") : matrixMode,
      targetLabel: built.targetLabel,
      safetyWarning,
      sendWarnings: matrixSendState?.warnings,
      dryRunStatus,
    });
    const confirmed = await showConfirm(prompt.message, {
      title: prompt.title,
      tone: "warning",
      confirmText: prompt.confirmText,
      cancelText: "取消",
    });
    if (!confirmed) return;
    if (matrixStaleRef.current || matrixIdRef.current !== matrixId) {
      showAlert("确认期间矩阵参数或目标材料已修改，已拦截发送，请先重新生成矩阵。", {
        title: "标定矩阵已过期",
        tone: "warning",
      });
      return;
    }
    if (blockIfMatrixDeviceUnavailable()) return;
    if (connectionTargetKey(labConnectionFormRef.current) !== expectedTargetKey) {
      const msg = "确认期间目标设备已变更，已拦截发送，请核对设备后再重新发送。";
      setMatrixStatus(msg);
      showAlert(msg, { title: "目标设备已变更 · 拦截发送", tone: "warning" });
      return;
    }

    setMatrixBusy(true);
    setMatrixStatus(`正在握手并向 ${built.targetLabel} 下发标定矩阵...`);
    try {
      const res = await postJson("/api/material-lab/send", built.payload);
      setMatrixBusy(false);
      const outcome = matrixSendOutcome(res, built);
      if (outcome.sendState) setMatrixSendState(outcome.sendState);
      setMatrixStatus(outcome.status);
      if (outcome.poll) startMatrixPolling(matrixId);
      if (res.status === 409 && res.data?.detail?.error_code === "preview_machine_mismatch") {
        void showAlert(res.data?.result || outcome.status, {
          title: "目标机器不一致 · 请重新生成预览",
          tone: "warning",
        });
      }
    } catch (e) {
      setMatrixBusy(false);
      setMatrixStatus(`发送网络异常: ${e.message}`);
    }
    });
  };

  // One bounded request at a time; loss of contact is not a completed/failed job.
  const startMatrixPolling = (calibrationId) => {
    matrixPollRef.current?.();
    let state = { id: calibrationId, kind: "calibration", status: "sending", progress: null };
    const stop = startJobPolling(
      (signal) => postJson("/api/material-lab/status", { calibration_id: calibrationId }, { signal }),
      (res) => {
        state = applyJobPoll(state, calibrationId, "calibration", res);
        // 状态转移在 matrixPollOutcome 里（纯函数、有单测）；提示与是否结束不依赖上一次发送状态，
        // 发送状态在更新函数里基于最新值合并，查询失败时原样保留
        const outcome = matrixPollOutcome(null, state, res);
        setMatrixSendState((previous) => matrixPollOutcome(previous, state, res).sendState);
        setMatrixStatus(outcome.status);
        if (outcome.terminal) {
          stop();
          matrixPollRef.current = null;
        }
      },
    );
    matrixPollRef.current = stop;
  };

  // Select Best Cell and Save（按生成该矩阵时绑定的材料、厚度与模式精确写回）
  const handleSaveBestCell = async (cellIndex) => {
    if (!matrixId || savingCellRef.current) return;
    const cellNumber = cellIndex + 1;
    const targetMat = matrixPreview?.material || selectedMaterial;
    const targetThick = Number(matrixPreview?.thickness_mm) || Number(selectedThickness);
    const targetLaserMode = matrixPreview?.laser_mode || (matrixMode === "cut" ? "cut" : "engrave");
    const targetEngravingMode =
      targetLaserMode === "cut"
        ? ""
        : matrixPreview?.engraving_mode || (matrixMode === "outline" ? "outline" : "raster");
    const targetUiMode = targetLaserMode === "cut" ? "cut" : targetEngravingMode || "raster";
    const cell = matrixPreview?.cells?.[cellIndex] || {};

    let saveTo = null;
    const machineTarget = currentLabTarget;
    const machineLabel = registeredMachine?.display_name || machineTarget;
    if (registeredMachine && machineTarget) {
      const thickLabel = matrixPreview?.surface_entry ? "表面通用" : `${targetThick} mm`;
      const modeLabel = machineMaterialModeLabel(targetUiMode);
      const cellSummary = cell.power != null && cell.speed != null
        ? `功率 ${powerScaleToPercent(cell.power)}% · 速度 ${cell.speed} mm/min · ${cell.passes ?? 1} 遍`
        : "";
      const chosen = await askSaveTarget({
        title: "选这一格存到哪里？",
        subtitle: `单元格 #${cellNumber}（${targetMat} · ${thickLabel} · ${modeLabel}）${cellSummary ? `：${cellSummary}` : ""}`,
        defaultChoice: defaultSelectCellSaveTarget(matrixPreview),
        confirmText: "确认保存",
        options: [
          {
            value: "machine",
            title: `这台机器（${machineLabel}）`,
            detail: "只存为这台机器的实测参数，不影响其他机器和通用推荐",
          },
          {
            value: "library",
            title: "通用推荐",
            detail: "写入通用材料库，所有机器在没有实测值时都会用它",
          },
          {
            value: "both",
            title: "两边都存",
            detail: "同时存为这台机器的实测参数，并更新通用推荐",
          },
        ],
      });
      if (!chosen) return;
      if (matrixIdRef.current !== matrixId || savingCellRef.current) return;
      saveTo = chosen;
    }

    savingCellRef.current = true;
    setSavingCell(true);

    const prevSelectedCellNum = selectedCellNum;
    setSelectedCellNum(cellNumber);
    setMatrixStatus(`正在保存最佳单元格 #${cellNumber}...`);

    try {
      const res = await postJson("/api/material-lab/select-cell", {
        calibration_id: matrixId,
        cell_number: cellNumber,
        material: targetMat,
        thickness_mm: targetThick,
        laser_mode: targetLaserMode,
        engraving_mode: targetEngravingMode,
        ...(saveTo ? { save_to: saveTo, target: machineTarget } : {}),
      });
      if (res.ok && res.data?.success) {
        const savedSurface = res.data.result?.selected_cell?.surface === true;
        const thickDesc = savedSurface ? "表面通用" : `${targetThick}mm`;
        if (saveTo === "machine") {
          setMatrixStatus(`已将单元格 #${cellNumber} 存为这台机器（${machineLabel}）的「${targetMat} ${thickDesc}」实测参数！`);
        } else if (saveTo === "both") {
          setMatrixStatus(`已将单元格 #${cellNumber} 同时存为这台机器实测与「${targetMat} ${thickDesc}」通用推荐！`);
        } else {
          setMatrixStatus(
            `已将单元格 #${cellNumber} 保存为「${targetMat} ${thickDesc}」推荐参数！`,
          );
        }
        setActiveMode(targetUiMode);
        // 向导的线距 / 矩阵步骤：光栅选格写回成功即算完成
        if (targetLaserMode !== "cut" && targetEngravingMode === "raster") {
          const wizardStep = matrixPreview?.test_type === "interval" ? "interval" : "matrix";
          // 进度键与向导读取时一致：厚度用材料库里的原始键（如 "3.0"），不用解析后的数字
          const wizardThickness = savedSurface
            ? "surface"
            : Number(selectedThickness) === targetThick ? String(selectedThickness) : String(targetThick);
          updateWizard(markWizardStep(readWizardState(), wizardStep, "done", {
            materialKey: wizardMaterialKey(targetMat, wizardThickness),
            note: wizardStep === "interval"
              ? `线距 ${cell.line_interval_mm ?? "-"} mm（#${cellNumber}）`
              : `功率 ${cell.power != null ? `${powerScaleToPercent(cell.power)}%（S${cell.power}）` : "-"} · 速度 ${cell.speed ?? "-"} mm/min（#${cellNumber}）`,
          }));
        }
        notifyMaterialsUpdated();
        if (saveTo === "machine" || saveTo === "both") {
          await refreshMachines();
        }
        if (saveTo !== "machine") {
          await loadBootstrap({
            material: targetMat,
            thickness: savedSurface ? "surface" : String(targetThick),
            mode: targetUiMode,
          });
        }
      } else {
        setSelectedCellNum(prevSelectedCellNum);
        setMatrixStatus(`保存单元格失败: ${res.data?.result || "错误"}`);
      }
    } catch (e) {
      setSelectedCellNum(prevSelectedCellNum);
      setMatrixStatus(`保存单元格网络异常: ${e.message}`);
    } finally {
      savingCellRef.current = false;
      setSavingCell(false);
    }
  };

  // 向导：把右侧矩阵面板设成线距测试 / 功率 × 速度矩阵（光栅），由用户照常生成、确认发送、选格
  const prepareWizardMatrix = (kind) => {
    handleModeChange("raster");
    setMatrixTestType(kind === "interval" ? "interval" : "matrix");
    if (kind !== "interval") {
      setMatrixXAxis("power");
      setMatrixYAxis("speed");
    }
    setMatrixStatus(
      kind === "interval"
        ? "向导：已设为线距测试，点【生成矩阵】→【发送测试】（会先确认），刻完点选最好的方块"
        : "向导：已设为功率 × 速度矩阵（用材料库线距），点【生成矩阵】→【发送测试】，刻完点选最好的格子",
    );
    try {
      document.getElementById("lab-matrix-card")?.scrollIntoView({ behavior: "smooth", block: "start" });
    } catch {
      // 滚动失败不影响设置
    }
  };

  // 向导测试图案（双向扫描偏移 / 过扫描 / 切缝）：只生成并显示在矩阵面板，发送仍走【发送测试】的确认框
  const generateWizardPattern = async (payload) => {
    const wizardCtxSnapshot = currentWizardContextSig;
    setMatrixBusy(true);
    setMatrixStatus("正在生成向导测试刀路...");
    try {
      const res = await postJson("/api/material-lab/preview", {
        ...payload,
        work_area_width_mm: effectiveWorkspaceLimits.x_travel_mm,
        work_area_height_mm: effectiveWorkspaceLimits.y_travel_mm,
        ...drawConnectionPayload(labConnectionForm),
        ...labMotionPayload,
      });
      if (res.ok && res.data?.success && res.data.result?.calibration_id) {
        const record = res.data.result;
        matrixPollRef.current?.();
        setMatrixId(record.calibration_id);
        setMatrixPreview(record);
        setMatrixSignature(currentMatrixSig);
        setWizardContextSig(wizardCtxSnapshot);
        setSelectedCellNum(null);
        setMatrixSendState(null);
        const est = record.time_estimate?.estimated_minutes;
        const warnList = Array.isArray(record.warnings)
          ? record.warnings.filter((w) => typeof w === "string" && w.trim())
          : [];
        const warnStr = warnList.length > 0 ? `；⚠️ ${warnList.join("；")}` : "";
        setMatrixStatus(
          `向导测试已生成（${record.cell_count || 0} 块，外框 ${Number(record.width_mm || 0).toFixed(0)}×${Number(record.height_mm || 0).toFixed(0)} mm${typeof est === "number" ? `，约 ${est.toFixed(1)} 分钟` : ""}）；放好样板后点【发送测试】${warnStr}`,
        );
        return record;
      }
      setMatrixStatus(`生成失败: ${res.data?.result || res.error || "校验未通过"}`);
      return null;
    } catch (e) {
      setMatrixStatus(`生成网络异常: ${e.message}`);
      return null;
    } finally {
      setMatrixBusy(false);
    }
  };

  // Filter materials（同时支持搜材料名和别名）
  const needle = searchQuery.trim().toLowerCase();
  const filteredMaterials = Object.keys(materials).filter((name) => {
    if (!needle) return true;
    if (name.toLowerCase().includes(needle)) return true;
    const aliasList = materials[name]?.aliases;
    return Array.isArray(aliasList) && aliasList.some((a) => String(a).toLowerCase().includes(needle));
  });

  const currentMatThicknesses = Object.keys(materials[selectedMaterial]?.thicknesses || {});
  const matrixModeInfo = resolveMatrixModeParams(matrixMode);

  return (
    <div className="material-lab-page ob-page">
      {readOnly && (
        <div role="note" className="lab-box">
          已连接电脑 MOSS：材料只能查看和用于加工，修改请在电脑上进行。
        </div>
      )}
      {loadError && (
        <div role="alert" className="lab-box">
          {loadError}
        </div>
      )}
      {machinesLoadError && (
        <div role="alert" className="lab-box">
          {machinesLoadError}
        </div>
      )}
      {/* 工具条：页面标题已在顶栏；展示当前库内材料数量，文件路径放悬停提示 */}
      <div className="ob-toolbar">
        <div className="ob-toolbar-info" title={sourcePath ? `材料库文件：${sourcePath}` : undefined}>
          <span>共 {Object.keys(materials).length} 种材料{selectedMaterial ? ` · 当前：${selectedMaterial}` : ""}</span>
        </div>

        <div className="lab-row">
          {onNavigate && selectedMaterial && (
            <button
              type="button"
              className="btn btn-ghost"
              onClick={handleApplyToWorkbench}
              title="带着当前选中的材质与厚度前往雕刻工作台"
            >
              <ArrowUpRight size={13} className="lab-icon" />
              去工作台使用
            </button>
          )}
          {!readOnly && (
            <button type="button" className="btn btn-ghost" onClick={handleSaveRecent} title="从最近的工作流提取真实加工参数">
              <Bookmark size={13} className="lab-icon" />
              套用最近
            </button>
          )}
          <button type="button" className="btn btn-ghost" onClick={handleExport} title="导出材料库 JSON">
            <Download size={13} className="lab-icon" />
            导出库
          </button>
          {!readOnly && (
            <label className="btn btn-ghost lab-label" title="导入外部材料库（支持合并或整库替换）">
              <Upload size={13} className="lab-icon" />
              导入
              <input type="file" accept=".json,application/json" onChange={handleImportFile} className="lab-field" />
            </label>
          )}
        </div>
      </div>

      <CalibrationWizard
        wizard={wizard}
        onWizardChange={updateWizard}
        material={selectedMaterial}
        thickness={selectedThickness}
        readOnly={readOnly}
        onPrepareMatrix={prepareWizardMatrix}
        onGeneratePattern={generateWizardPattern}
        patternPreview={matrixPreview}
        patternStale={matrixStale}
        busy={matrixBusy}
        running={isMatrixRunning}
        onSend={handleSendMatrix}
        connectionForm={labConnectionForm}
      />

      {/* 三栏：材料库表格、材料参数、校准矩阵（技术书 §9.5.5 B） */}
      <div className="ob-lab">
        {/* Left Column: Material Tree */}
        <LabLibraryPanel
          materials={materials}
          filteredMaterials={filteredMaterials}
          searchQuery={searchQuery}
          setSearchQuery={setSearchQuery}
          readOnly={readOnly}
          selectedMaterial={selectedMaterial}
          selectedThickness={selectedThickness}
          handleSelectMaterialAndThick={handleSelectMaterialAndThick}
          setMaterialModalData={setMaterialModalData}
          setShowMaterialModal={setShowMaterialModal}
        />

        {/* Middle Column: Parameter Editor */}
        <LabParamsPanel
          materials={materials}
          readOnly={readOnly}
          selectedMaterial={selectedMaterial}
          selectedThickness={selectedThickness}
          currentMatThicknesses={currentMatThicknesses}
          hasSavedCell={hasSavedCell}
          isDirty={isParamsDirty}
          handleResetParams={handleResetParams}
          editorStatus={editorStatus}
          activeMode={activeMode}
          handleModeChange={handleModeChange}
          handleDeleteCurrentThickness={handleDeleteCurrentThickness}
          handleSaveParams={handleSaveParams}
          setMaterialModalData={setMaterialModalData}
          setShowMaterialModal={setShowMaterialModal}
          minPower={minPower}
          setMinPower={setMinPower}
          maxPower={maxPower}
          setMaxPower={setMaxPower}
          feedRate={feedRate}
          setFeedRate={setFeedRate}
          travelRate={travelRate}
          setTravelRate={setTravelRate}
          passes={passes}
          setPasses={setPasses}
          pixelSize={pixelSize}
          setPixelSize={setPixelSize}
          threshold={threshold}
          setThreshold={setThreshold}
          aliases={aliases}
          setAliases={setAliases}
          entryTitle={entryTitle}
          setEntryTitle={setEntryTitle}
          notes={notes}
          setNotes={setNotes}
          registeredMachine={registeredMachine}
          clearingMode={clearingMode}
          onClearMachineParam={handleClearMachineParam}
        />

        {/* Right Column: Calibration Grid Matrix */}
        <div className="hud-card ob-card lab-row-4" id="lab-matrix-card">
          <FoldHeader id="lab-matrix" title="校准矩阵" />
          <LabMatrixSettings
            selectedMaterial={selectedMaterial}
            selectedThickness={selectedThickness}
            matrixMode={matrixMode}
            matrixModeInfo={matrixModeInfo}
            changeMatrixMode={changeMatrixMode}
            matrixStatus={matrixStatus}
            matrixPowerMin={matrixPowerMin}
            setMatrixPowerMin={setMatrixPowerMin}
            matrixPowerMax={matrixPowerMax}
            setMatrixPowerMax={setMatrixPowerMax}
            matrixSpeedMin={matrixSpeedMin}
            setMatrixSpeedMin={setMatrixSpeedMin}
            matrixSpeedMax={matrixSpeedMax}
            setMatrixSpeedMax={setMatrixSpeedMax}
            matrixRows={matrixRows}
            setMatrixRows={setMatrixRows}
            matrixCols={matrixCols}
            setMatrixCols={setMatrixCols}
            matrixTestType={matrixTestType}
            setMatrixTestType={setMatrixTestType}
            matrixIntervalMin={matrixIntervalMin}
            setMatrixIntervalMin={setMatrixIntervalMin}
            matrixIntervalMax={matrixIntervalMax}
            setMatrixIntervalMax={setMatrixIntervalMax}
            matrixIntervalCount={matrixIntervalCount}
            setMatrixIntervalCount={setMatrixIntervalCount}
            matrixXAxis={matrixXAxis}
            setMatrixXAxis={setMatrixXAxis}
            matrixYAxis={matrixYAxis}
            setMatrixYAxis={setMatrixYAxis}
            matrixPassesMin={matrixPassesMin}
            setMatrixPassesMin={setMatrixPassesMin}
            matrixPassesMax={matrixPassesMax}
            setMatrixPassesMax={setMatrixPassesMax}
            matrixLabels={matrixLabels}
            setMatrixLabels={setMatrixLabels}
            matrixLaserClass={matrixLaserClass}
            onChangeLaserClass={handleChangeLaserClass}
            workspaceLimits={effectiveWorkspaceLimits}
          />

          {/* Device Connection Summary（与全站共用统一设备连接弹窗） */}
          <LabConnectionBar
            connectionForm={{
              connection_mode: connectionMode,
              port: serialPort,
              baudrate,
              network_host: matrixHost,
              network_telnet_port: telnetPort,
            }}
            connectionStatus={connectionStatus}
            onOpenConnection={onOpenConnection}
            disabled={matrixBusy || isMatrixRunning}
          />

          <div className="lab-action-bar">
            <button
              type="button"
              className={`btn ${!matrixId || matrixStale ? "btn-hud-primary" : "btn-ghost"}`}
              onClick={handleGenerateMatrix}
              disabled={matrixBusy || isMatrixRunning || !selectedMaterial}
            >
              <Grid size={13} className="lab-icon" />
              {matrixTestType === "card"
                ? matrixId && matrixStale ? "重新生成测试卡" : "生成测试卡"
                : matrixId && matrixStale ? "重新生成矩阵" : "生成矩阵"}
            </button>
            {matrixPreview && !matrixStale && (
              <button
                type="button"
                className="btn btn-ghost"
                onClick={handleExportMatrixGcode}
                disabled={matrixBusy || isMatrixRunning}
                title="导出标定矩阵 G-code（可在数字孪生页离线仿真预览）"
              >
                <Download size={13} className="lab-icon" />
                导出刀路
              </button>
            )}
            {(() => {
              const externalBusy = isExternalMachineBusy(connectionStatus, isMatrixRunning);
              const externalReason = externalBusy ? externalMachineBusyReason(connectionStatus) : "";
              return (
                <button
                  type="button"
                  className={`btn ${matrixId && !matrixStale && !isMatrixRunning && !externalBusy ? "btn-hud-fire" : "btn-ghost"}`}
                  onClick={handleSendMatrix}
                  disabled={matrixBusy || isMatrixRunning || externalBusy || !matrixId || matrixStale}
                  title={
                    externalBusy
                      ? externalReason
                      : !matrixId
                        ? matrixTestType === "card"
                          ? "请先点击「生成测试卡」生成综合测试卡刀路"
                          : "请先点击「生成矩阵」生成标定刀路"
                        : matrixStale
                          ? matrixTestType === "card"
                            ? "标定条件已修改，请先点击「重新生成测试卡」"
                            : "标定条件已修改，请先点击「重新生成矩阵」"
                          : undefined
                  }
                >
                  <Send size={13} className="lab-icon" />
                  {isMatrixRunning ? "正在下发测试…" : externalBusy ? "激光机运行中" : "发送测试"}
                </button>
              );
            })()}
            {isMatrixRunning && (
              <button
                type="button"
                className="btn btn-danger"
                onClick={handleStopMatrix}
              >
                <Square size={13} className="lab-icon" />
                停止测试
              </button>
            )}
          </div>

          {matrixStale && (
            <div className="lab-stale-note" role="status">
              标定条件已修改，当前网格仍是上一版预览；请先点击「{matrixTestType === "card" ? "重新生成测试卡" : "重新生成矩阵"}」后再发送测试。
            </div>
          )}

          {/* Matrix interactive preview grid */}
          <LabMatrixGrid
            matrixPreview={matrixPreview}
            matrixCols={matrixCols}
            readOnly={readOnly}
            selectedMaterial={selectedMaterial}
            selectedThickness={selectedThickness}
            selectedCellNum={selectedCellNum}
            handleSaveBestCell={handleSaveBestCell}
            matrixSendState={matrixSendState}
            savingCell={savingCell}
            testType={matrixTestType}
          />
        </div>
      </div>

      {/* Material Add / Edit / Delete Modal */}
      <MaterialModal
        visible={showMaterialModal && !readOnly}
        initialData={materialModalData}
        connectedMachine={connectedMachineForModal}
        onClose={() => setShowMaterialModal(false)}
        onSaved={(saved) => {
          setShowMaterialModal(false);
          if (Array.isArray(saved?.machines)) {
            setMachinesStatus({ machines: saved.machines });
          } else {
            void refreshMachines();
          }
          const nextName = saved?.name || materialModalData?.name || selectedMaterial;
          void loadBootstrap({ material: nextName });
        }}
        onDeleted={() => {
          setShowMaterialModal(false);
          void loadBootstrap();
          void refreshMachines();
        }}
      />

      <MaterialSaveTargetModal
        visible={Boolean(saveTargetPrompt)}
        title={saveTargetPrompt?.title}
        subtitle={saveTargetPrompt?.subtitle}
        options={saveTargetPrompt?.options || []}
        defaultChoice={saveTargetPrompt?.defaultChoice || ""}
        confirmText={saveTargetPrompt?.confirmText || "确认保存"}
        onCancel={() => finishSaveTarget(null)}
        onConfirm={(choice) => finishSaveTarget(choice)}
      />
    </div>
  );
}
