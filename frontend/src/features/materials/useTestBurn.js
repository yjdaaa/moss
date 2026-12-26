import { useCallback, useEffect, useMemo, useRef } from "react";
import { apiFetch, DEFAULT_READ_TIMEOUT_MS, getJson, postJson as defaultPostJson } from "../../api/client.js";
import { showAlert, showConfirm, showEstopResult } from "../../appDialog.js";
import {
  applyJobPoll,
  createLaunchId,
  GENERATION_UNAVAILABLE,
  launchIndeterminateMessage,
  launchNotStartedMessage,
  pollLaunchStatusAndVoid,
  startJobPolling,
  watchApprovedLaunch,
} from "../../approvalJobMonitor.js";
import { settleInFlight, trackInFlight } from "../../app/inFlightTargets.js";
import { markWizardStep, readWizardState, wizardMaterialKey, writeWizardState } from "../../calibrationWizard.js";
import { dryRunChangedDuringConfirmReason, isDryRunEnabled } from "../../confirmSend.js";
import { useLabMatrixState } from "../../components/material-lab/useLabMatrixState.js";
import {
  connectedTargetMismatch,
  connectionTargetKey,
  describeConnectedTargetKey,
  resolveSoftLimitSendWarning,
} from "../../deviceConnection.js";
import { drawConnectionPayload, drawTargetLabel, drawTargetReady } from "../../drawConnection.js";
import { estopPressCount } from "../../estopBus.js";
import {
  estopTargetArgs,
  estopTargetFromDescription,
  formatEstopTargetLabel,
  connectedEstopTarget,
  estopResultTargets,
  jobEstopContext,
  withConnectedEstopTarget,
} from "../../globalEstop.js";
import { formatDryRunConfirmNotice } from "../../laserBenchPrompt.js";
import { defaultSelectCellSaveTarget, machineMaterialModeLabel } from "../../machineMaterials.js";
import {
  MATERIAL_LAB_INTENT_EVENT,
  buildMatrixConfirmPrompt,
  buildMatrixPreviewPayload,
  buildMatrixSendRequest,
  checkMatrixFitsWorkspace,
  defaultLaserClassForMachine,
  estimateMatrixDimensionsMm,
  isMatrixStale,
  isWizardPatternStale,
  laserClassLabel,
  matrixInputSignature,
  matrixPollOutcome,
  matrixSendOutcome,
  normalizeLaserClass,
  powerScaleToPercent,
  resolveMatrixModeParams,
  takeMaterialLabIntent,
  wizardPatternContextSignature,
} from "../../materialLabState.js";
import { notifyMaterialsUpdated } from "../../materialSelectState.js";
import { exportFile, savedMessage } from "../../saveFile.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { usePageEmergencyStop } from "../../usePageEstop.js";
import { runExclusive } from "../../workbenchParams.js";

export const ACTIVE_TEST_BURN_STORAGE_KEY = "moss.activeTestBurn.v1";

const RUNNING_STATUSES = new Set(["pending", "preparing", "sending", "running", "awaiting_completion"]);
const DEFAULT_LIMITS = Object.freeze({ x_travel_mm: 100, y_travel_mm: 100 });
const EMPTY_OBJ = Object.freeze({});

function readStoredTestBurn(storage = globalThis.sessionStorage) {
  try {
    const raw = storage?.getItem?.(ACTIVE_TEST_BURN_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    const id = String(parsed?.calibrationId || "").trim();
    if (!id) return null;
    return {
      calibrationId: id,
      material: String(parsed?.material || "").trim(),
      thickness: String(parsed?.thickness ?? "").trim(),
      mode: String(parsed?.mode || "raster").trim(),
      testType: String(parsed?.testType || "card").trim(),
      running: Boolean(parsed?.running),
    };
  } catch {
    return null;
  }
}

function writeStoredTestBurn(entry, storage = globalThis.sessionStorage) {
  try {
    if (!entry?.calibrationId) {
      storage?.removeItem?.(ACTIVE_TEST_BURN_STORAGE_KEY);
      return;
    }
    storage?.setItem?.(ACTIVE_TEST_BURN_STORAGE_KEY, JSON.stringify(entry));
  } catch {
    // 浏览器禁用 sessionStorage 时仅保留内存态
  }
}

/** 格式化后端返回的预计时间（无真值时显式返回“未知”，不编造数字）。 */
export function formatEstimatedDuration(timeEstimate) {
  const sec = Number(timeEstimate?.estimated_seconds);
  const min = Number(timeEstimate?.estimated_minutes);
  if (Number.isFinite(sec) && sec > 0) {
    if (sec < 60) return `约 ${Math.max(1, Math.round(sec))} 秒`;
    const mins = Math.floor(sec / 60);
    const remSec = Math.round(sec % 60);
    if (remSec === 0) return `约 ${mins} 分钟`;
    return `约 ${mins} 分 ${remSec} 秒`;
  }
  if (Number.isFinite(min) && min > 0) {
    if (min < 1) return `约 ${Math.max(1, Math.round(min * 60))} 秒`;
    return `约 ${Number(min.toFixed(1))} 分钟`;
  }
  return "未知";
}

function friendlyWizardPatternLine(preview) {
  if (!preview?.wizard_pattern) return "";
  const cells = Array.isArray(preview.cells) ? preview.cells : [];
  if (preview.test_type === "scan_offset") {
    return `来回对齐测试：${cells.length} 个实心小方块，速度 ${cells.map((c) => c.speed).join(" / ")} mm/min`;
  }
  if (preview.test_type === "overscan") {
    const over = Number(cells[1]?.overscan_mm);
    return `两头多走一点对比：左块不加过扫描，右块 ${Number.isFinite(over) ? over.toFixed(1) : "-"} mm`;
  }
  if (preview.test_type === "kerf") {
    const cell = cells[0] || {};
    const powerText = cell.power != null ? `${powerScaleToPercent(cell.power)}%` : "按切割参数";
    return `切缝测试：功率 ${powerText} · 速度 ${cell.speed ?? "-"} mm/min × ${cell.passes ?? 1} 遍，切一个 ${preview.square_mm ?? 20} mm 方块，会切穿材料`;
  }
  return "";
}

function friendlySendOutcome(outcome) {
  if (!outcome) return outcome;
  if (outcome.kind === "sending") {
    const total = outcome.sendState?.total_lines || 0;
    const warns = Array.isArray(outcome.sendState?.warnings) ? outcome.sendState.warnings : [];
    const warnSuffix = warns.length > 0 ? `；注意：${warns.join("；")}` : "";
    return {
      ...outcome,
      status: total > 0 ? `正在试刻（0 / ${total} 行）…${warnSuffix}` : `正在试刻…${warnSuffix}`,
    };
  }
  if (outcome.kind === "unknown") {
    return {
      ...outcome,
      status: "结果未知（连接中断或超时），正在查询机器状态，请不要重复开始；需要停机请按急停。",
    };
  }
  if (outcome.kind === "failed") {
    const reason = String(outcome.status || "").replace(/^发送失败:\s*/, "");
    return {
      ...outcome,
      status: `没能开始试刻：${reason || "条件未满足"}`,
    };
  }
  return outcome;
}

function friendlyPollOutcome(outcome, job, res, { isWizard = false } = {}) {
  if (!outcome) return outcome;
  if (outcome.indeterminate) {
    return {
      ...outcome,
      status: launchIndeterminateMessage(job),
    };
  }
  if (outcome.notStarted) {
    return {
      ...outcome,
      status: launchNotStartedMessage(job),
    };
  }
  if (job?.awaitingLaunch && job?.connectionLost) {
    return {
      ...outcome,
      status: "状态未知：结果未知（连接中断或超时），正在按启动编号核实，请不要重复开始；需要停机请按急停。",
    };
  }
  if (job?.connectionLost) {
    return {
      ...outcome,
      status: "暂时查不到机器状态，正在重试；机器可能还在刻，请到机器旁确认。",
    };
  }
  const sr = res?.data?.result?.send_result || {};
  if (outcome.terminal) {
    if (job.status === "completed") {
      return {
        ...outcome,
        status: isWizard ? "刻好了，用尺量一下再填数" : "刻好了，挑一格最好看的",
      };
    }
    const errSuffix = sr.error ? `（${sr.error}）` : "";
    return {
      ...outcome,
      status:
        job.status === "cancelled"
          ? `试刻已停下来，请到机器旁确认状态${errSuffix}`
          : `试刻没完成，请到机器旁确认状态${errSuffix}`,
    };
  }
  const sent = job.progress?.sent ?? outcome.sendState?.lines_sent ?? 0;
  const total = job.progress?.total ?? outcome.sendState?.total_lines ?? 0;
  return {
    ...outcome,
    status: total > 0 ? `正在试刻（${sent} / ${total} 行）…` : "正在试刻…",
  };
}

/**
 * 构造发送试刻 / 校准图案前的完整二次确认框配置（对齐安全底线与 AppDialog 结构化清单）。
 * 必列：目标设备、尺寸、功率与速度范围、预计时间、风险、空跑状态、护目镜；默认焦点在“取消”防回车出光；
 * 切缝测试写明“会切穿材料”。
 */
export function buildTestBurnConfirmDialog({
  preview,
  material,
  thickness,
  mode,
  targetLabel,
  safetyWarning = "",
  sendWarnings = [],
  dryRunStatus = null,
  requireRepeatCheck = false,
} = {}) {
  const legacy = buildMatrixConfirmPrompt({
    preview,
    material,
    thickness,
    mode,
    targetLabel,
    safetyWarning,
    sendWarnings,
    dryRunStatus,
  });
  const modeInfo = resolveMatrixModeParams(mode);
  const mat = preview?.material || material || "当前材料";
  const thickText = preview?.surface_entry ? "表面通用" : `${preview?.thickness_mm ?? thickness ?? "-"} mm`;
  const width = Number(preview?.width_mm ?? preview?.card_layout?.width_mm);
  const height = Number(preview?.height_mm ?? preview?.card_layout?.height_mm);
  const sizeText = Number.isFinite(width) && Number.isFinite(height)
    ? `${Number(width.toFixed(1))} × ${Number(height.toFixed(1))} mm`
    : "未知";
  const cellCount = preview?.cell_count || preview?.cells?.length || 0;
  const pMin = preview?.power_min;
  const pMax = preview?.power_max;
  const powerText = Number.isFinite(Number(pMin)) && Number.isFinite(Number(pMax))
    ? `${powerScaleToPercent(pMin)}% ~ ${powerScaleToPercent(pMax)}%`
    : "按图案参数";
  const sMin = preview?.speed_min;
  const sMax = preview?.speed_max;
  const speedText = Number.isFinite(Number(sMin)) && Number.isFinite(Number(sMax))
    ? `${Math.round(Number(sMin))} ~ ${Math.round(Number(sMax))} mm/min`
    : "按图案参数";
  const durationText = formatEstimatedDuration(preview?.time_estimate);
  const dryRunActive = Boolean(dryRunStatus?.active || dryRunStatus?.enabled);
  const dryRunNotice = formatDryRunConfirmNotice(dryRunStatus);
  const dryRunLabel = dryRunActive ? "空跑中（激光不出光）" : "正常出光";
  const patternLine = friendlyWizardPatternLine(preview);
  const isKerf = preview?.wizard_pattern && preview?.test_type === "kerf";
  const isCard = preview?.test_type === "card";
  const isInterval = preview?.test_type === "interval";

  const contentSummary = patternLine
    ? patternLine
    : isCard
      ? `综合测试卡（${laserClassLabel(preview?.laser_class)} · ${cellCount} 格 + 灰阶条）`
      : isInterval
        ? `线距测试（${preview?.interval_min_mm ?? "-"} ~ ${preview?.interval_max_mm ?? "-"} mm · ${cellCount} 块）`
        : `${modeInfo.label}试刻格子（${cellCount} 格）`;

  const items = [
    { label: "目标设备", value: targetLabel || "未指定", mono: true },
    { label: "材料", value: `${mat} · ${thickText}` },
    { label: "测试内容", value: contentSummary },
    { label: "尺寸", value: sizeText, mono: true },
    { label: "功率范围", value: powerText, mono: true },
    { label: "速度范围", value: speedText, mono: true },
    { label: "预计时间", value: durationText },
    { label: "空跑状态", value: dryRunLabel },
    { label: "从哪里开始", value: "当前激光头位置（左下角）" },
  ];

  const warningParts = [];
  if (isKerf) {
    warningParts.push("切缝测试会切穿材料，请垫好蜂窝板或废料底板。");
  }
  for (const w of legacy.warnings || []) {
    warningParts.push(w);
  }
  warningParts.push("请确认样板放稳、排风开启并已佩戴护目镜，手和易燃物远离台面。");

  return {
    title: isKerf
      ? "确认开始切缝测试（会切穿材料）"
      : isCard
        ? "确认开始试刻测试卡"
        : "确认开始试刻",
    confirmText: "确认开始试刻",
    cancelText: "取消",
    tone: "warning",
    defaultFocus: "cancel",
    message: dryRunNotice
      ? `${dryRunNotice}`
      : isKerf
        ? "激光马上会亮，本次测试会按切割参数切穿材料。"
        : "激光马上会亮，请先核对以下信息。",
    items,
    warning: {
      tone: "warn",
      title: isKerf ? "会切穿材料 · 请戴好护目镜" : "安全提醒",
      text: warningParts.join(" "),
    },
    ...(requireRepeatCheck
      ? { requireCheck: "上次可能已刻过。我已经换了料，或挪了位置", danger: true }
      : {}),
    legacyMessage: legacy.message,
  };
}

/**
 * 试刻与校准测试图案的生成、确认发送、轮询、急停、导出刀路与选格写回 hook（material.md §3.5）。
 * - 可挂在外壳层：通过 `sessionStorage` 记 `calibration_id`，弹层关掉再打开能无缝接上正在刻的那块；
 * - 完整守卫过期、目标变更、通道失配、设备忙、确认到发送之间按急停、409 机器不匹配与 status 0 / 网络异常结果未知；
 * - 选格写回始终取测试记录里的材料/厚度/用途，不用当前选中项。
 */
export function useTestBurn({
  machine,
  connectionStatus = null,
  dryRunStatus = null,
  materials = {},
  material = "",
  thickness = "",
  readOnly = false,
  defaultTestType = null,
  restoreActive = false,
  active = true,
  postJsonFn = defaultPostJson,
  startJobPollingFn = startJobPolling,
  askSaveTarget = null,
  onWizardChange = null,
  onSelectModeAfterSave = null,
  onReloadLibrary = null,
  onIntentApplied = null,
} = {}) {
  const lab = useLabMatrixState();
  const {
    initialIntent: pendingLabIntent,
    matrixMode,
    matrixRows,
    matrixCols,
    matrixPowerMin,
    matrixPowerMax,
    matrixSpeedMin,
    matrixSpeedMax,
    matrixTestType,
    matrixLaserClass,
    matrixXAxis,
    matrixYAxis,
    matrixIntervalMin,
    matrixIntervalMax,
    matrixIntervalCount,
    matrixPassesMin,
    matrixPassesMax,
    matrixLabels,
    matrixPreview,
    matrixSignature,
    wizardContextSig,
    matrixId,
    selectedCellNum,
    matrixBusy,
    matrixSendState,
    changeMatrixMode,
    clampSurfaceMatrixMode,
    applyLabIntent,
    applyWizardMatrixPreset,
    setMatrixTestType,
    setMatrixLaserClass,
    setMatrixStatus,
    setMatrixBusy,
    startMatrixBusy,
    finishMatrixBusy,
    applyPreviewGenerated,
    applySendOutcome,
    applyPollResult,
    beginSaveCell,
    revertSaveCell,
    finishSaveCell,
  } = lab;

  // 新版试刻默认用综合测试卡（支持拍照读卡），仅当没有一次性跳转意图时初始化一次
  const defaultTypeAppliedRef = useRef(false);
  useEffect(() => {
    if (defaultTypeAppliedRef.current) return;
    defaultTypeAppliedRef.current = true;
    if (defaultTestType && !pendingLabIntent?.testType) {
      setMatrixTestType(defaultTestType);
    }
  }, [defaultTestType, pendingLabIntent, setMatrixTestType]);

  const mountedRef = useRef(true);
  const laserClassEditedRef = useRef(Boolean(pendingLabIntent?.laserClass));
  const prevLabTargetRef = useRef(machine?.target || "");
  const labConnectionFormRef = useRef(machine?.form || {});
  labConnectionFormRef.current = machine?.form || {};
  const connectionStatusRef = useRef(connectionStatus);
  connectionStatusRef.current = connectionStatus;
  const dryRunStatusRef = useRef(dryRunStatus);
  dryRunStatusRef.current = dryRunStatus;
  const sendMatrixFlowRef = useRef(false);
  const savingCellRef = useRef(false);
  const matrixPollRef = useRef(null);
  const activeInFlightIdRef = useRef("");
  const indeterminateIdsRef = useRef(new Set());

  const askSaveTargetRef = useRef(askSaveTarget);
  const onWizardChangeRef = useRef(onWizardChange);
  const onSelectModeAfterSaveRef = useRef(onSelectModeAfterSave);
  const onReloadLibraryRef = useRef(onReloadLibrary);
  const onIntentAppliedRef = useRef(onIntentApplied);
  const machineRef = useRef(machine);
  const postJsonRef = useRef(postJsonFn);
  const startJobPollingRef = useRef(startJobPollingFn);
  askSaveTargetRef.current = askSaveTarget;
  onWizardChangeRef.current = onWizardChange;
  onSelectModeAfterSaveRef.current = onSelectModeAfterSave;
  onReloadLibraryRef.current = onReloadLibrary;
  onIntentAppliedRef.current = onIntentApplied;
  machineRef.current = machine;
  postJsonRef.current = postJsonFn;
  startJobPollingRef.current = startJobPollingFn;

  const currentLabTarget = machine?.target || "";
  const currentTargetKey = machine?.targetKey || "";
  const isCurrentTargetConnected = Boolean(machine?.connected);
  const registeredMachine = machine?.registeredMachine || null;
  const effectiveWorkspaceLimits = machine?.limits || DEFAULT_LIMITS;
  const labMotionPayload = machine?.motionPayload || EMPTY_OBJ;
  const labWorkAreaSig = machine?.workAreaSig || "100x100";
  const labMotionSig = machine?.motionSig || "{}";
  const labFillSig = machine?.fillSig || "";

  const currentWizardContextSig = wizardPatternContextSignature({
    workArea: labWorkAreaSig,
    motionSig: labMotionSig,
    fillSig: labFillSig,
    targetKey: currentTargetKey,
  });

  const currentMatrixSig = matrixInputSignature({
    material,
    thickness,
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

  // A8：外壳层 shellTestBurn 与“让它刻得更准”共用实例，向导图案按图案记录自己的材料/厚度与机器上下文判过期，
  // 防止外壳 testBurnSheet 停在默认材料时误把新材料的校准图案判成过期（当前页面换材料由 matchingPatternFor 过滤）
  const wizardPatternStale = isWizardPatternStale({
    pattern: matrixPreview,
    material: matrixPreview?.wizard_pattern ? (matrixPreview.material || material) : material,
    thickness: matrixPreview?.wizard_pattern
      ? (matrixPreview.surface_entry
          ? "surface"
          : matrixPreview.thickness_mm != null
            ? String(matrixPreview.thickness_mm)
            : thickness)
      : thickness,
    savedContextSig: wizardContextSig,
    currentContextSig: currentWizardContextSig,
  });

  const matrixStale =
    Boolean(matrixId)
    && (matrixPreview?.wizard_pattern ? wizardPatternStale : isMatrixStale(matrixSignature, currentMatrixSig));

  const matrixStaleRef = useRef(matrixStale);
  matrixStaleRef.current = matrixStale;
  const wizardContextSigRef = useRef(wizardContextSig);
  wizardContextSigRef.current = wizardContextSig;
  const currentWizardContextSigRef = useRef(currentWizardContextSig);
  currentWizardContextSigRef.current = currentWizardContextSig;
  const matrixIdRef = useRef(matrixId);
  matrixIdRef.current = matrixId;
  const matrixPreviewRef = useRef(matrixPreview);
  matrixPreviewRef.current = matrixPreview;
  const matrixSendStateRef = useRef(matrixSendState);
  matrixSendStateRef.current = matrixSendState;
  const matrixBusyRef = useRef(matrixBusy);
  matrixBusyRef.current = matrixBusy;

  const isMatrixRunning = RUNNING_STATUSES.has(matrixSendState?.status);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      matrixPollRef.current?.();
      matrixPollRef.current = null;
    };
  }, []);

  // A6：顶栏常驻急停与「停止」共用——在途试刻时停试刻目标（可见时一并涵盖实际已连接设备）；
  // 没在试刻时只发按下那一刻连着的设备，绝不向表单残存旧地址发急停
  const handleStopMatrix = usePageEmergencyStop(
    ({ connectedTarget = connectedEstopTarget(connectionStatus) }) => withConnectedEstopTarget(
      isMatrixRunning
        ? { ...jobEstopContext(matrixId, matrixSendState?.target), ...(active ? {} : { consume: false }) }
        : null,
      active ? connectedTarget : null,
    ),
    (outcome, run, reportContexts = []) => {
      const targetLabels = [
        ...new Set(
          [reportContexts]
            .flat()
            .map((ctx) => formatEstopTargetLabel(ctx?.target))
            .filter(Boolean),
        ),
      ];
      const targetLabel = targetLabels.join("、");
      const rawMsg = outcome.message || (outcome.kind === "sent" ? "急停已发送" : "停止发送失败");
      const failedDetail =
        targetLabel && !rawMsg.includes(targetLabel) ? `${targetLabel}：${rawMsg}` : rawMsg;
      const msg = outcome.kind === "sent"
        ? `${rawMsg}。软件停止不等于断电，请到机器旁确认；必要时按实体急停。`
        : `${failedDetail}。请立即按机器实体急停按钮！`;
      setMatrixStatus(msg);
      void showEstopResult(msg, {
        run,
        title: outcome.kind === "sent" ? "已发送急停" : "急停未确认",
        tone: outcome.kind === "sent" ? "warning" : "error",
        target: estopResultTargets(reportContexts),
      });
    },
  );

  // 读取当前连接机器激光器类型：未连上时重置回默认（用户手改过的不覆盖）
  useEffect(() => {
    if (prevLabTargetRef.current !== currentLabTarget) {
      prevLabTargetRef.current = currentLabTarget;
      laserClassEditedRef.current = false;
    }
    if (!isCurrentTargetConnected) {
      if (!laserClassEditedRef.current) {
        setMatrixLaserClass("diode_low");
      }
      return undefined;
    }
    if (machine?.machines && !laserClassEditedRef.current) {
      setMatrixLaserClass(defaultLaserClassForMachine(machine.machines, currentLabTarget));
    }
    return undefined;
  }, [currentLabTarget, isCurrentTargetConnected, machine?.machines, setMatrixLaserClass]);

  // 响应跨页一次性跳转意图（绝不自动生成或自动发送）
  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const onLabIntent = (event) => {
      const fromStorage = takeMaterialLabIntent();
      const intent = event?.detail?.testType ? event.detail : fromStorage;
      if (!intent?.testType) return;
      if (intent.laserClass) {
        laserClassEditedRef.current = true;
      }
      applyLabIntent(intent);
      onIntentAppliedRef.current?.(intent);
    };
    window.addEventListener(MATERIAL_LAB_INTENT_EVENT, onLabIntent);
    return () => window.removeEventListener(MATERIAL_LAB_INTENT_EVENT, onLabIntent);
  }, [applyLabIntent]);

  const startMatrixPolling = useCallback(
    (
      calibrationId,
      { initialTarget = null, persist = restoreActive, launchId = "", awaitingLaunch = false } = {},
    ) => {
      matrixPollRef.current?.();
      activeInFlightIdRef.current = calibrationId;
      trackInFlight(calibrationId, initialTarget || null);
      let state = {
        id: calibrationId,
        kind: "calibration",
        status: "sending",
        progress: null,
        launchId: launchId || "",
        awaitingLaunch: Boolean(awaitingLaunch),
        launchConfirmedStarted: !awaitingLaunch,
        connectionLost: Boolean(awaitingLaunch),
      };
      const stop = startJobPollingRef.current(
        (signal) =>
          pollLaunchStatusAndVoid({
            launchId: state.launchId,
            allowVoid: Boolean(state.awaitingLaunch && !state.launchConfirmedStarted),
            signal,
            fetchStatus: (sig) =>
              postJsonRef.current(
                "/api/material-lab/status",
                {
                  calibration_id: calibrationId,
                  ...(state.launchId ? { launch_id: state.launchId } : {}),
                },
                { signal: sig },
              ),
            voidLaunch: (lid, sig) =>
              postJsonRef.current(
                "/api/launches/void",
                { launch_id: lid, record_id: calibrationId },
                { signal: sig },
              ),
          }),
        (res) => {
          if (!mountedRef.current) return;
          state = applyJobPoll(state, calibrationId, "calibration", res);
          const rawOutcome = matrixPollOutcome(matrixSendStateRef.current, state, res);
          const isWizard = Boolean(matrixPreviewRef.current?.wizard_pattern || res?.data?.result?.wizard_pattern);
          const outcome = friendlyPollOutcome(rawOutcome, state, res, { isWizard });
          applyPollResult(state, res, outcome);
          if (outcome.terminal) {
            stop();
            matrixPollRef.current = null;
            settleInFlight(calibrationId);
            if (activeInFlightIdRef.current === calibrationId) {
              activeInFlightIdRef.current = "";
            }
            if (outcome.indeterminate) {
              indeterminateIdsRef.current.add(calibrationId);
              const maybeSha = String(
                matrixPreviewRef.current?.confirmation_snapshot?.gcode_sha256
                || matrixPreviewRef.current?.artifacts?.gcode_sha256
                || matrixPreviewRef.current?.gcode_sha256
                || res?.data?.result?.gcode_sha256
                || "",
              ).trim();
              if (maybeSha) indeterminateIdsRef.current.add(maybeSha);
              void showAlert(launchIndeterminateMessage(state), {
                title: "无法确认是否启动 · 请现场核实",
                tone: "warning",
              });
            }
            if (persist) {
              const prevStored = readStoredTestBurn();
              if (prevStored?.calibrationId === calibrationId) {
                writeStoredTestBurn(
                  state.status === "completed" || outcome.notStarted || outcome.indeterminate
                    ? { ...prevStored, running: false }
                    : null,
                );
              }
            }
          }
        },
      );
      matrixPollRef.current = stop;
    },
    [applyPollResult, restoreActive],
  );

  /**
   * 从 sessionStorage 恢复上次在刻或待选格的试刻记录（供外壳层 / 重开弹层接续进度）。
   */
  const restoreFromStorage = useCallback(async () => {
    const stored = readStoredTestBurn();
    if (!stored?.calibrationId) return null;
    const res = await postJsonRef.current(
      "/api/material-lab/status",
      { calibration_id: stored.calibrationId },
      { timeoutMs: DEFAULT_READ_TIMEOUT_MS },
    );
    if (!mountedRef.current || !res.ok || !res.data?.success || !res.data.result) {
      return null;
    }
    const rec = res.data.result;
    const recMode = rec.laser_mode === "cut"
      ? "cut"
      : rec.engraving_mode === "outline"
        ? "outline"
        : "raster";
    const sr = rec.send_result || null;
    const recStatus = sr?.status || rec.status || "";
    const running = RUNNING_STATUSES.has(recStatus) || sr?.running === true;
    applyPreviewGenerated({
      calibrationId: rec.calibration_id || stored.calibrationId,
      preview: rec,
      matrixSignature: matrixInputSignature({
        material: rec.material || stored.material,
        thickness: rec.surface_entry ? "surface" : String(rec.thickness_mm ?? stored.thickness),
        mode: recMode,
        rows: rec.rows || matrixRows,
        cols: rec.columns || matrixCols,
        powerMin: rec.power_min ?? matrixPowerMin,
        powerMax: rec.power_max ?? matrixPowerMax,
        speedMin: rec.speed_min ?? matrixSpeedMin,
        speedMax: rec.speed_max ?? matrixSpeedMax,
        testType: rec.test_type || stored.testType || "card",
        xAxis: rec.x_axis || matrixXAxis,
        yAxis: rec.y_axis || matrixYAxis,
        intervalMin: rec.interval_min_mm ?? matrixIntervalMin,
        intervalMax: rec.interval_max_mm ?? matrixIntervalMax,
        intervalCount: rec.columns || matrixIntervalCount,
        passesMin: rec.passes_min ?? matrixPassesMin,
        passesMax: rec.passes_max ?? matrixPassesMax,
        labels: rec.labels?.enabled ?? matrixLabels,
        laserClass: rec.laser_class || matrixLaserClass,
        workArea: labWorkAreaSig,
        motionSig: labMotionSig,
        fillSig: labFillSig,
        targetKey: currentTargetKey,
      }),
      wizardContextSig: rec.wizard_pattern ? currentWizardContextSig : "",
      status: running
        ? `已接上正在进行的试刻（${sr?.lines_sent || 0} / ${sr?.total_lines || 0} 行）…`
        : recStatus === "completed"
          ? "刻好了，挑一格最好看的"
          : "已恢复上次生成的试刻记录",
    });
    if (sr || recStatus) {
      applySendOutcome({
        kind: running ? "sending" : recStatus || "prepared",
        sendState: {
          status: running ? (recStatus || "sending") : recStatus,
          lines_sent: sr?.lines_sent ?? 0,
          total_lines: sr?.total_lines ?? 0,
          target: sr?.target,
          error: sr?.error,
        },
        status: running
          ? `已接上正在进行的试刻（${sr?.lines_sent || 0} / ${sr?.total_lines || 0} 行）…`
          : recStatus === "completed"
            ? "刻好了，挑一格最好看的"
            : undefined,
      });
    }
    if (running) {
      startMatrixPolling(rec.calibration_id || stored.calibrationId, {
        initialTarget: estopTargetFromDescription(sr?.target) || null,
        persist: true,
      });
    }
    return rec;
  }, [
    applyPreviewGenerated,
    applySendOutcome,
    currentTargetKey,
    currentWizardContextSig,
    labFillSig,
    labMotionSig,
    labWorkAreaSig,
    matrixCols,
    matrixIntervalCount,
    matrixIntervalMax,
    matrixIntervalMin,
    matrixLabels,
    matrixLaserClass,
    matrixPassesMax,
    matrixPassesMin,
    matrixPowerMax,
    matrixPowerMin,
    matrixRows,
    matrixSpeedMax,
    matrixSpeedMin,
    matrixXAxis,
    matrixYAxis,
    startMatrixPolling,
  ]);

  const restoredOnceRef = useRef(false);
  useEffect(() => {
    if (!restoreActive || restoredOnceRef.current) return;
    restoredOnceRef.current = true;
    void restoreFromStorage();
  }, [restoreActive, restoreFromStorage]);

  const clearActiveSession = useCallback(() => {
    writeStoredTestBurn(null);
  }, []);

  const handleChangeLaserClass = useCallback(
    (nextValue) => {
      const nextClass = normalizeLaserClass(nextValue);
      laserClassEditedRef.current = true;
      setMatrixLaserClass(nextClass);
      if (readOnly || !isCurrentTargetConnected || !currentLabTarget) return;
      void postJsonRef.current("/api/machines", {
        action: "set_laser_class",
        target: currentLabTarget,
        laser_class: nextClass,
      }).then((res) => {
        if (!mountedRef.current) return;
        if (res.ok && res.data?.success) {
          machineRef.current?.setMachinesError?.("");
          return;
        }
        if (res.status === 404 || res.data?.detail?.error_code === "machine_not_registered") {
          return;
        }
        machineRef.current?.setMachinesError?.(
          `激光器类型保存失败（仅本次生效）：${res.data?.result || `HTTP ${res.status || 0}`}`,
        );
      });
    },
    [readOnly, isCurrentTargetConnected, currentLabTarget, setMatrixLaserClass],
  );

  /**
   * 生成标定矩阵 / 线距测试 / 综合测试卡（只生成，不出光）。
   */
  const handleGenerateMatrix = useCallback(async (overrides = null) => {
    const targetMaterial = overrides?.material ?? material;
    const targetThickness = overrides?.thickness ?? thickness;
    const targetMode = overrides?.mode ?? matrixMode;
    const targetTestType = overrides?.testType ?? matrixTestType;
    const targetLaserClass = overrides?.laserClass ?? matrixLaserClass;

    if (!targetMaterial) {
      showAlert("请先选择或新建一种材料", { title: "缺少材料", tone: "warning" });
      return null;
    }
    const modeInfo = resolveMatrixModeParams(targetMode);
    const sigSnapshot = matrixInputSignature({
      material: targetMaterial,
      thickness: targetThickness,
      mode: targetMode,
      rows: overrides?.rows ?? matrixRows,
      cols: overrides?.cols ?? matrixCols,
      powerMin: overrides?.powerMin ?? matrixPowerMin,
      powerMax: overrides?.powerMax ?? matrixPowerMax,
      speedMin: overrides?.speedMin ?? matrixSpeedMin,
      speedMax: overrides?.speedMax ?? matrixSpeedMax,
      testType: targetTestType,
      xAxis: overrides?.xAxis ?? matrixXAxis,
      yAxis: overrides?.yAxis ?? matrixYAxis,
      intervalMin: overrides?.intervalMin ?? matrixIntervalMin,
      intervalMax: overrides?.intervalMax ?? matrixIntervalMax,
      intervalCount: overrides?.intervalCount ?? matrixIntervalCount,
      passesMin: overrides?.passesMin ?? matrixPassesMin,
      passesMax: overrides?.passesMax ?? matrixPassesMax,
      labels: overrides?.labels ?? matrixLabels,
      laserClass: targetLaserClass,
      workArea: labWorkAreaSig,
      motionSig: labMotionSig,
      fillSig: labFillSig,
      targetKey: currentTargetKey,
    });
    const numericThickness = Object.keys(materials[targetMaterial]?.thicknesses || {})
      .map(Number)
      .find((value) => Number.isFinite(value) && value > 0);
    const built = buildMatrixPreviewPayload({
      material: targetMaterial,
      thickness: targetThickness,
      fallbackThickness: numericThickness || 3,
      mode: targetMode,
      testType: targetTestType,
      rows: overrides?.rows ?? matrixRows,
      cols: overrides?.cols ?? matrixCols,
      powerMin: overrides?.powerMin ?? matrixPowerMin,
      powerMax: overrides?.powerMax ?? matrixPowerMax,
      speedMin: overrides?.speedMin ?? matrixSpeedMin,
      speedMax: overrides?.speedMax ?? matrixSpeedMax,
      xAxis: overrides?.xAxis ?? matrixXAxis,
      yAxis: overrides?.yAxis ?? matrixYAxis,
      intervalMin: overrides?.intervalMin ?? matrixIntervalMin,
      intervalMax: overrides?.intervalMax ?? matrixIntervalMax,
      intervalCount: overrides?.intervalCount ?? matrixIntervalCount,
      passesMin: overrides?.passesMin ?? matrixPassesMin,
      passesMax: overrides?.passesMax ?? matrixPassesMax,
      labels: overrides?.labels ?? matrixLabels,
      laserClass: targetLaserClass,
    });
    if (built.error) {
      setMatrixStatus(`生成失败: ${built.error}`);
      return null;
    }
    const estimatedDims = estimateMatrixDimensionsMm({
      testType: targetTestType,
      rows: overrides?.rows ?? matrixRows,
      cols: overrides?.cols ?? matrixCols,
      intervalCount: overrides?.intervalCount ?? matrixIntervalCount,
      yAxis: overrides?.yAxis ?? matrixYAxis,
      speedMax: overrides?.speedMax ?? matrixSpeedMax,
      powerMax: overrides?.powerMax ?? matrixPowerMax,
      intervalMax: overrides?.intervalMax ?? matrixIntervalMax,
      passesMax: overrides?.passesMax ?? matrixPassesMax,
      labels: overrides?.labels ?? matrixLabels,
    });
    const fitCheck = checkMatrixFitsWorkspace(estimatedDims, effectiveWorkspaceLimits, {
      testType: targetTestType,
    });
    if (!fitCheck.ok) {
      setMatrixStatus(`生成失败: ${fitCheck.error}`);
      void showAlert(fitCheck.error, {
        title: targetTestType === "card" ? "综合测试卡超出当前行程" : "矩阵超出当前行程",
        tone: "warning",
      });
      return null;
    }
    const payload = {
      ...built.payload,
      work_area_width_mm: effectiveWorkspaceLimits.x_travel_mm,
      work_area_height_mm: effectiveWorkspaceLimits.y_travel_mm,
      ...(isCurrentTargetConnected ? drawConnectionPayload(labConnectionFormRef.current) : {}),
      ...labMotionPayload,
    };
    const testLabel =
      targetTestType === "interval"
        ? "线距测试"
        : targetTestType === "card"
          ? "综合测试卡"
          : `「${modeInfo.label}」试刻格子`;
    matrixBusyRef.current = true;
    startMatrixBusy(`正在准备${testLabel}预览…`);

    try {
      const res = await postJsonRef.current("/api/material-lab/preview", payload);
      if (res.ok && res.data?.success && res.data.result?.calibration_id) {
        const resData = res.data.result;
        matrixPollRef.current?.();
        matrixPollRef.current = null;
        const estText = resData.time_estimate ? formatEstimatedDuration(resData.time_estimate) : "";
        const sizeStr = resData.width_mm && resData.height_mm
          ? `，约 ${Number(resData.width_mm).toFixed(0)}×${Number(resData.height_mm).toFixed(0)} mm`
          : "";
        const warnList = Array.isArray(resData.warnings)
          ? resData.warnings.filter((w) => typeof w === "string" && w.trim())
          : [];
        const warnStr = warnList.length > 0 ? `；注意：${warnList.join("；")}` : "";
        const generatedLabel =
          resData.test_type === "interval"
            ? "线距测试"
            : resData.test_type === "card"
              ? "综合测试卡"
              : `${modeInfo.label}试刻格子`;
        matrixBusyRef.current = false;
        applyPreviewGenerated({
          calibrationId: resData.calibration_id,
          preview: resData,
          matrixSignature: sigSnapshot,
          wizardContextSig: "",
          status: `${generatedLabel}准备好了（${resData.cell_count || 0} 格${sizeStr}${estText && estText !== "未知" ? `，${estText}` : ""}），放好材料就能开始${warnStr}`,
        });
        matrixIdRef.current = resData.calibration_id;
        matrixPreviewRef.current = resData;
        matrixStaleRef.current = false;
        if (restoreActive) {
          writeStoredTestBurn({
            calibrationId: resData.calibration_id,
            material: resData.material || targetMaterial,
            thickness: resData.surface_entry ? "surface" : String(resData.thickness_mm ?? targetThickness),
            mode: targetMode,
            testType: resData.test_type || targetTestType,
            running: false,
          });
        }
        return { record: resData, signature: sigSnapshot };
      }
      matrixBusyRef.current = false;
      if (res.ok && res.data?.success) {
        finishMatrixBusy("生成失败：服务端未返回标定编号，请重启或更新 MOSS");
      } else {
        finishMatrixBusy(`生成失败: ${res.data?.result || "校验未通过"}`);
      }
      return null;
    } catch (e) {
      matrixBusyRef.current = false;
      const msg = e instanceof Error ? e.message : String(e);
      finishMatrixBusy(`矩阵生成网络异常: ${msg}`);
      return null;
    }
  }, [
    material,
    thickness,
    matrixMode,
    matrixTestType,
    matrixLaserClass,
    matrixRows,
    matrixCols,
    matrixPowerMin,
    matrixPowerMax,
    matrixSpeedMin,
    matrixSpeedMax,
    matrixXAxis,
    matrixYAxis,
    matrixIntervalMin,
    matrixIntervalMax,
    matrixIntervalCount,
    matrixPassesMin,
    matrixPassesMax,
    matrixLabels,
    labWorkAreaSig,
    labMotionSig,
    labFillSig,
    currentTargetKey,
    materials,
    effectiveWorkspaceLimits,
    isCurrentTargetConnected,
    labMotionPayload,
    startMatrixBusy,
    applyPreviewGenerated,
    finishMatrixBusy,
    setMatrixStatus,
    restoreActive,
  ]);

  /**
   * 生成向导测试图案（双向扫描偏移 / 过扫描 / 切缝）：只生成，不发送；发送一律走确认框。
   */
  const generateWizardPattern = useCallback(
    async (payload) => {
      const wizardCtxSnapshot = currentWizardContextSig;
      matrixBusyRef.current = true;
      startMatrixBusy("正在准备测试方块…");
      try {
        const res = await postJsonRef.current("/api/material-lab/preview", {
          ...payload,
          work_area_width_mm: effectiveWorkspaceLimits.x_travel_mm,
          work_area_height_mm: effectiveWorkspaceLimits.y_travel_mm,
          ...(isCurrentTargetConnected ? drawConnectionPayload(labConnectionFormRef.current) : {}),
          ...labMotionPayload,
        });
        if (res.ok && res.data?.success && res.data.result?.calibration_id) {
          const record = res.data.result;
          matrixPollRef.current?.();
          matrixPollRef.current = null;
          const estText = record.time_estimate ? formatEstimatedDuration(record.time_estimate) : "";
          const warnList = Array.isArray(record.warnings)
            ? record.warnings.filter((w) => typeof w === "string" && w.trim())
            : [];
          const warnStr = warnList.length > 0 ? `；注意：${warnList.join("；")}` : "";
          matrixBusyRef.current = false;
          applyPreviewGenerated({
            calibrationId: record.calibration_id,
            preview: record,
            matrixSignature: currentMatrixSig,
            wizardContextSig: wizardCtxSnapshot,
            status: `测试方块准备好了（${record.cell_count || 0} 块，${Number(record.width_mm || 0).toFixed(0)}×${Number(record.height_mm || 0).toFixed(0)} mm${estText && estText !== "未知" ? `，${estText}` : ""}），放好材料就能开始${warnStr}`,
          });
          matrixIdRef.current = record.calibration_id;
          matrixPreviewRef.current = record;
          matrixStaleRef.current = false;
          return record;
        }
        matrixBusyRef.current = false;
        finishMatrixBusy(`生成失败: ${res.data?.result || res.error || "校验未通过"}`);
        return null;
      } catch (e) {
        matrixBusyRef.current = false;
        const msg = e instanceof Error ? e.message : String(e);
        finishMatrixBusy(`生成网络异常: ${msg}`);
        return null;
      } finally {
        matrixBusyRef.current = false;
        if (mountedRef.current) setMatrixBusy(false);
      }
    },
    [
      currentWizardContextSig,
      effectiveWorkspaceLimits,
      isCurrentTargetConnected,
      labMotionPayload,
      currentMatrixSig,
      startMatrixBusy,
      applyPreviewGenerated,
      finishMatrixBusy,
      setMatrixBusy,
    ],
  );

  const handleExportMatrixGcode = useCallback(async () => {
    const preview = matrixPreviewRef.current;
    const id = matrixIdRef.current;
    const gcodeFile = preview?.gcode_file || preview?.artifacts?.gcode_file;
    const url = preview?.web?.gcode_download_url
      || (gcodeFile ? `/preview?path=${encodeURIComponent(gcodeFile)}&download=1` : "");
    if (!url) return;
    try {
      const response = await apiFetch(url);
      if (!response.ok) {
        throw new Error(`读取标定刀路失败（HTTP ${response.status}）`);
      }
      const blob = await response.blob();
      const saved = await exportFile(blob, gcodeFile || `${id || "calibration"}.gcode`, "标定矩阵 G-code ");
      setMatrixStatus(savedMessage("标定矩阵 G-code ", saved));
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      showAlert(msg, { title: "导出标定 G-code 失败", tone: "error" });
    }
  }, [setMatrixStatus]);

  const blockIfMatrixDeviceUnavailable = useCallback(() => {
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
  }, [setMatrixStatus]);

  /**
   * 确认并下发试刻 / 校准刀路（【安全】）：
   * 1. runExclusive 防双击；
   * 2. 确认前后均复核：是否过期、是否更换目标、是否连着另一通道或机器忙；
   * 3. 确认框弹出到发送前按了急停（estopPressCount 变化）立即中止，绝不发送；
   * 4. 409 preview_machine_mismatch 提示重生成；status 0 断连转入轮询绝不说失败。
   */
  const handleSendMatrix = useCallback(
    async (options = null) => {
      const {
        overrideRecord = null,
        structuredDialog = true,
        expectedSelectionRef = null,
      } = options || {};
      if (matrixBusyRef.current) return undefined;
      return runExclusive(sendMatrixFlowRef, async () => {
        if (matrixBusyRef.current) return { ok: false, reason: "busy" };
        const activeId = overrideRecord?.calibration_id || matrixIdRef.current;
        const activePreview = overrideRecord || matrixPreviewRef.current;
        const isCurrentSendStale = () => {
          if (activePreview?.wizard_pattern) {
            const sel = expectedSelectionRef?.current;
            return isWizardPatternStale({
              pattern: activePreview,
              material: sel?.material || activePreview.material || material,
              thickness:
                sel?.thickness != null && sel.thickness !== ""
                  ? sel.thickness
                  : activePreview.surface_entry
                    ? "surface"
                    : activePreview.thickness_mm != null
                      ? String(activePreview.thickness_mm)
                      : thickness,
              savedContextSig: wizardContextSigRef.current,
              currentContextSig: currentWizardContextSigRef.current,
            });
          }
          return matrixStaleRef.current;
        };
        if (!overrideRecord && isCurrentSendStale()) {
          showAlert("材料或参数改过了，请先重新生成预览再开始。", {
            title: "测试图已过期",
            tone: "warning",
          });
          return { ok: false, reason: "stale" };
        }
        const liveForm = labConnectionFormRef.current;
        const built = buildMatrixSendRequest({
          calibrationId: activeId,
          connectionMode: liveForm.connection_mode,
          networkHost: liveForm.network_host,
          telnetPort: liveForm.network_telnet_port,
          serialPort: liveForm.port,
          baudrate: liveForm.baudrate,
        });
        if (built.error) {
          showAlert(built.error, { title: "缺少发送条件", tone: "warning" });
          return { ok: false, reason: "invalid_request", error: built.error };
        }
        if (blockIfMatrixDeviceUnavailable()) return { ok: false, reason: "device_unavailable" };
        const expectedTargetKey = connectionTargetKey(liveForm);
        const estopCountBeforeConfirm = estopPressCount();
        const dryRunAtConfirm = isDryRunEnabled(dryRunStatusRef.current);

        const safetyWarning = resolveSoftLimitSendWarning(liveForm, undefined, connectionStatusRef.current);
        const activeSha = String(
          activePreview?.confirmation_snapshot?.gcode_sha256
          || activePreview?.artifacts?.gcode_sha256
          || activePreview?.gcode_sha256
          || "",
        ).trim();
        const requireRepeatCheck =
          indeterminateIdsRef.current.has(activeId)
          || Boolean(activeSha && indeterminateIdsRef.current.has(activeSha));
        const dialog = buildTestBurnConfirmDialog({
          preview: activePreview,
          material: activePreview?.wizard_pattern ? activePreview.material || material : material,
          thickness: activePreview?.wizard_pattern
            ? String(activePreview.thickness_mm ?? thickness)
            : thickness,
          mode: activePreview?.wizard_pattern
            ? (activePreview.laser_mode === "cut" ? "cut" : "raster")
            : matrixMode,
          targetLabel: built.targetLabel,
          safetyWarning,
          sendWarnings: matrixSendStateRef.current?.warnings,
          dryRunStatus: dryRunStatusRef.current,
          requireRepeatCheck,
        });
        const confirmed = await showConfirm(
          structuredDialog ? dialog.message : dialog.legacyMessage,
          structuredDialog
            ? {
                title: dialog.title,
                tone: dialog.tone,
                items: dialog.items,
                warning: dialog.warning,
                danger: Boolean(dialog.danger),
                requireCheck: dialog.requireCheck,
                confirmText: dialog.confirmText,
                cancelText: dialog.cancelText,
                defaultFocus: dialog.defaultFocus || "cancel",
              }
            : {
                title: dialog.title,
                tone: "warning",
                danger: Boolean(dialog.danger),
                requireCheck: dialog.requireCheck,
                confirmText: dialog.confirmText,
                cancelText: "取消",
                defaultFocus: "cancel",
              },
        );
        if (!confirmed) return { ok: false, reason: "cancelled" };
        const launchId = await createLaunchId();
        if (!launchId) {
          setMatrixStatus(GENERATION_UNAVAILABLE);
          return { ok: false, reason: "generation_unavailable" };
        }
        if (estopPressCount() !== estopCountBeforeConfirm) {
          const msg = "确认期间按下了急停，已拦截本次试刻发送。";
          setMatrixStatus(msg);
          return { ok: false, reason: "estop" };
        }
        const dryRunMismatch = dryRunChangedDuringConfirmReason(dryRunAtConfirm, dryRunStatusRef.current);
        if (dryRunMismatch) {
          setMatrixStatus(dryRunMismatch);
          showAlert(dryRunMismatch, { title: "空跑状态已变化 · 拦截试刻", tone: "warning" });
          return { ok: false, reason: "dry_run_changed" };
        }
        if (matrixStaleRef.current || matrixIdRef.current !== activeId) {
          showAlert("确认期间材料或参数改过了，已拦截发送，请重新生成预览。", {
            title: "测试图已过期",
            tone: "warning",
          });
          return { ok: false, reason: "stale_during_confirm" };
        }
        if (isCurrentSendStale()) {
          showAlert("确认期间材料或参数改过了，已拦截发送，请重新生成预览。", {
            title: "测试图已过期",
            tone: "warning",
          });
          return { ok: false, reason: "stale_during_confirm" };
        }
        if (blockIfMatrixDeviceUnavailable()) return { ok: false, reason: "device_unavailable" };
        if (connectionTargetKey(labConnectionFormRef.current) !== expectedTargetKey) {
          const msg = "确认期间目标设备已变更，已拦截发送，请核对设备后再重新发送。";
          setMatrixStatus(msg);
          showAlert(msg, { title: "目标设备已变更 · 拦截发送", tone: "warning" });
          return { ok: false, reason: "target_changed" };
        }

        const persistRunning = () => {
          if (!restoreActive) return;
          writeStoredTestBurn({
            calibrationId: activeId,
            material: activePreview?.material || material,
            thickness: activePreview?.surface_entry
              ? "surface"
              : String(activePreview?.thickness_mm ?? thickness),
            mode: matrixMode,
            testType: activePreview?.test_type || matrixTestType,
            running: true,
          });
        };

        matrixBusyRef.current = true;
        startMatrixBusy(`正在连接 ${built.targetLabel} 并准备试刻…`);
        const estopTarget = estopTargetArgs(built.estopForm);
        trackInFlight(activeId, estopTarget);
        try {
          const postJson = postJsonRef.current;
          const sendPayload = {
            ...built.payload,
            launch_id: launchId,
            ...(dryRunAtConfirm ? { require_dry_run: true } : {}),
          };
          const res = await postJson("/api/material-lab/send", sendPayload);
          const outcome = friendlySendOutcome(matrixSendOutcome(res, built));
          matrixBusyRef.current = false;
          applySendOutcome(outcome);
          if (outcome.poll) {
            if (outcome.kind === "sending") {
              indeterminateIdsRef.current.delete(activeId);
              if (activeSha) indeterminateIdsRef.current.delete(activeSha);
            }
            const resolvedTarget = estopTargetFromDescription(res?.data?.result?.send_result?.target) || estopTarget;
            startMatrixPolling(activeId, {
              initialTarget: resolvedTarget,
              persist: restoreActive,
              launchId,
              awaitingLaunch: outcome.kind === "unknown",
            });
            persistRunning();
          } else {
            settleInFlight(activeId);
          }
          if (outcome.kind === "approval") {
            watchApprovedLaunch({
              design: { launchId, workflowId: activeId, gcodeSha: activeSha },
              calibration: true,
              expiresAt: Number(res.data?.result?.expires_at),
              postJsonFn: postJsonRef.current,
              startPollingFn: startJobPollingRef.current,
              onResolved: (reply) => {
                if (reply.data.result.launch.state === "indeterminate") {
                  indeterminateIdsRef.current.add(activeId);
                  if (activeSha) indeterminateIdsRef.current.add(activeSha);
                }
              },
            });
          }
          if (res.status === 409 && res.data?.detail?.error_code === "preview_machine_mismatch") {
            void showAlert(res.data?.result || outcome.status, {
              title: "目标机器不一致 · 请重新生成预览",
              tone: "warning",
            });
          }
          return { ok: outcome.kind === "sending" || outcome.kind === "unknown", outcome };
        } catch {
          // 请求可能已发出：与 status 0 一样按“结果未知”持续按启动编号核实，绝不报失败、绝不结清急停目标
          const outcome = friendlySendOutcome(matrixSendOutcome({ ok: false, status: 0, data: null }, built));
          matrixBusyRef.current = false;
          applySendOutcome(outcome);
          startMatrixPolling(activeId, {
            initialTarget: estopTarget,
            persist: restoreActive,
            launchId,
            awaitingLaunch: true,
          });
          persistRunning();
          return { ok: true, outcome };
        }
      });
    },
    [
      material,
      thickness,
      matrixMode,
      matrixTestType,
      restoreActive,
      blockIfMatrixDeviceUnavailable,
      startMatrixBusy,
      applySendOutcome,
      startMatrixPolling,
      setMatrixStatus,
    ],
  );

  /**
   * 新版一键流：先生成最新测试图拿到后端真尺寸与真用时，生成通过后再弹确认框并发送。
   * 生成期间若按下急停，立即中止不再弹确认框或发送。
   */
  const generateAndSend = useCallback(
    async (overrides = null) => {
      const estopCountStart = estopPressCount();
      const generated = await handleGenerateMatrix(overrides);
      if (!generated?.record?.calibration_id) return { ok: false, reason: "generate_failed" };
      if (estopPressCount() !== estopCountStart) {
        setMatrixStatus("生成期间按下了急停，已中止发送。");
        return { ok: false, reason: "estop" };
      }
      return handleSendMatrix({ overrideRecord: generated.record, structuredDialog: true });
    },
    [handleGenerateMatrix, handleSendMatrix, setMatrixStatus],
  );

  /**
   * 选格保存（【安全】）：永远按测试记录里绑定的材料、厚度与用途写回，绝不用当前选中的材料/厚度。
   */
  const handleSaveBestCell = useCallback(
    async (cellIndex, { saveTo: explicitSaveTo = null, record = null } = {}) => {
      const activePreview = record || matrixPreviewRef.current;
      const activeId = activePreview?.calibration_id || matrixIdRef.current;
      if (!activeId || savingCellRef.current || readOnly) return { ok: false, cancelled: true };

      const cellNumber = cellIndex + 1;
      const targetMat = activePreview?.material || material;
      const targetThick = Number(activePreview?.thickness_mm) || Number(thickness);
      const targetLaserMode = activePreview?.laser_mode || (matrixMode === "cut" ? "cut" : "engrave");
      const targetEngravingMode = targetLaserMode === "cut"
        ? ""
        : activePreview?.engraving_mode || (matrixMode === "outline" ? "outline" : "raster");
      const targetUiMode = targetLaserMode === "cut" ? "cut" : targetEngravingMode || "raster";
      const cell = activePreview?.cells?.[cellIndex]
        || activePreview?.cells?.find((c) => Number(c?.cell_number) === cellNumber)
        || {};

      let saveTo = explicitSaveTo;
      const machineTarget = currentLabTarget;
      const machineLabel = registeredMachine?.display_name || machineTarget;
      if (!saveTo && registeredMachine && machineTarget && askSaveTargetRef.current) {
        const thickLabel = activePreview?.surface_entry ? "表面通用" : `${targetThick} mm`;
        const modeLabel = machineMaterialModeLabel(targetUiMode);
        const cellSummary = cell.power != null && cell.speed != null
          ? `功率 ${powerScaleToPercent(cell.power)}% · 速度 ${cell.speed} mm/min · ${cell.passes ?? 1} 遍`
          : "";
        const chosen = await askSaveTargetRef.current({
          title: "选这一格存到哪里？",
          subtitle: `单元格 #${cellNumber}（${targetMat} · ${thickLabel} · ${modeLabel}）${cellSummary ? `：${cellSummary}` : ""}`,
          defaultChoice: defaultSelectCellSaveTarget(activePreview),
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
        if (!chosen) return { ok: false, cancelled: true };
        if (matrixIdRef.current !== activeId || savingCellRef.current) return { ok: false, cancelled: true };
        saveTo = chosen;
      }

      savingCellRef.current = true;
      const prevSelectedCellNum = selectedCellNum;
      beginSaveCell(cellNumber);

      try {
        const res = await postJsonRef.current("/api/material-lab/select-cell", {
          calibration_id: activeId,
          cell_number: cellNumber,
          material: targetMat,
          ...(activePreview?.surface_entry ? { surface: true } : { thickness_mm: targetThick }),
          laser_mode: targetLaserMode,
          engraving_mode: targetEngravingMode,
          ...(saveTo && machineTarget ? { save_to: saveTo, target: machineTarget } : {}),
        });
        if (res.ok && res.data?.success) {
          const savedSurface = res.data.result?.selected_cell?.surface === true || activePreview?.surface_entry === true;
          const thickDesc = savedSurface ? "表面通用" : `${targetThick} mm`;
          if (saveTo === "machine") {
            setMatrixStatus(`已把第 ${cellNumber} 格存给这台机器（${machineLabel}）的「${targetMat} ${thickDesc}」`);
          } else if (saveTo === "both") {
            setMatrixStatus(`已把第 ${cellNumber} 格同时存给这台机器和「${targetMat} ${thickDesc}」通用推荐`);
          } else {
            setMatrixStatus(`已把第 ${cellNumber} 格存为「${targetMat} ${thickDesc}」通用推荐`);
          }
          onSelectModeAfterSaveRef.current?.(targetUiMode);

          if (targetLaserMode !== "cut" && targetEngravingMode === "raster") {
            const wizardStep = activePreview?.test_type === "interval" ? "interval" : "matrix";
            const wizardThickness = savedSurface
              ? "surface"
              : Number(thickness) === targetThick ? String(thickness) : String(targetThick);
            const nextWizard = markWizardStep(readWizardState(), wizardStep, "done", {
              materialKey: wizardMaterialKey(targetMat, wizardThickness),
              note: wizardStep === "interval"
                ? `线距 ${cell.line_interval_mm ?? "-"} mm（#${cellNumber}）`
                : `功率 ${cell.power != null ? `${powerScaleToPercent(cell.power)}%（S${cell.power}）` : "-"} · 速度 ${cell.speed ?? "-"} mm/min（#${cellNumber}）`,
            });
            writeWizardState(nextWizard);
            onWizardChangeRef.current?.(nextWizard);
          }

          notifyMaterialsUpdated();
          if (saveTo === "machine" || saveTo === "both") {
            await machineRef.current?.refreshMachines?.();
          }
          if (saveTo !== "machine") {
            await onReloadLibraryRef.current?.({
              material: targetMat,
              thickness: savedSurface ? "surface" : String(targetThick),
              mode: targetUiMode,
            });
          }
          return {
            ok: true,
            cellNumber,
            cell,
            material: targetMat,
            thickness: savedSurface ? "surface" : String(targetThick),
            mode: targetUiMode,
            testType: activePreview?.test_type || matrixTestType,
            saveTo: saveTo || "library",
            machineLabel,
          };
        }
        const errText = res.data?.result || "错误";
        revertSaveCell(prevSelectedCellNum, `保存单元格失败: ${errText}`);
        return { ok: false, error: errText };
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        revertSaveCell(prevSelectedCellNum, `保存单元格网络异常: ${msg}`);
        return { ok: false, error: msg };
      } finally {
        savingCellRef.current = false;
        finishSaveCell();
      }
    },
    [
      readOnly,
      material,
      thickness,
      matrixMode,
      matrixTestType,
      currentLabTarget,
      registeredMachine,
      selectedCellNum,
      beginSaveCell,
      setMatrixStatus,
      revertSaveCell,
      finishSaveCell,
    ],
  );

  // 未连机器时手动触发刷新名册（确保某些调用方可独立拉取）
  const syncMachineLaserClass = useCallback(async () => {
    if (!isCurrentTargetConnected || !currentLabTarget) return;
    const res = await getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
    if (!mountedRef.current || !res.ok || !res.data?.success) return;
    machineRef.current?.setMachines?.(res.data.result);
    if (!laserClassEditedRef.current) {
      setMatrixLaserClass(defaultLaserClassForMachine(res.data.result, currentLabTarget));
    }
  }, [isCurrentTargetConnected, currentLabTarget, setMatrixLaserClass]);

  const estimate = useMemo(
    () =>
      estimateMatrixDimensionsMm({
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
      }),
    [
      matrixTestType,
      matrixRows,
      matrixCols,
      matrixIntervalCount,
      matrixYAxis,
      matrixSpeedMax,
      matrixPowerMax,
      matrixIntervalMax,
      matrixPassesMax,
      matrixLabels,
    ],
  );

  return {
    ...lab,
    stale: matrixStale,
    matrixStale,
    wizardPatternStale,
    running: isMatrixRunning,
    isMatrixRunning,
    estimate,
    laserClass: matrixLaserClass,
    setLaserClass: handleChangeLaserClass,
    handleChangeLaserClass,
    generate: handleGenerateMatrix,
    handleGenerateMatrix,
    generateWizardPattern,
    confirmAndSend: handleSendMatrix,
    handleSendMatrix,
    generateAndSend,
    stop: handleStopMatrix,
    handleStopMatrix,
    exportGcode: handleExportMatrixGcode,
    handleExportMatrixGcode,
    saveBestCell: handleSaveBestCell,
    handleSaveBestCell,
    startMatrixPolling,
    restoreFromStorage,
    clearActiveSession,
    syncMachineLaserClass,
    changeMatrixMode,
    clampSurfaceMatrixMode,
    applyWizardMatrixPreset,
  };
}
