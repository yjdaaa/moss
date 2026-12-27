import { useCallback, useEffect, useMemo, useRef } from "react";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson as defaultPostJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import {
  createLaunchId,
  GENERATION_UNAVAILABLE,
  startJobPolling,
  watchApprovedLaunch,
} from "../../shared/job/approvalJobMonitor.js";
import { dryRunChangedDuringConfirmReason, isDryRunEnabled } from "../../shared/job/confirmSend.js";
import { useLabMatrixState } from "./lab/useLabMatrixState.js";
import {
  connectedTargetMismatch,
  connectionTargetKey,
  describeConnectedTargetKey,
  resolveSoftLimitSendWarning,
} from "../../shared/device/deviceConnection.js";
import { drawTargetLabel, drawTargetReady } from "../../shared/engrave/drawConnection.js";
import { estopPressCount } from "../../shared/job/estopBus.js";
import {
  MATERIAL_LAB_INTENT_EVENT,
  buildMatrixSendRequest,
  defaultLaserClassForMachine,
  estimateMatrixDimensionsMm,
  isMatrixStale,
  isWizardPatternStale,
  matrixInputSignature,
  matrixSendOutcome,
  normalizeLaserClass,
  takeMaterialLabIntent,
  wizardPatternContextSignature,
} from "./materialLabState.js";
import { externalMachineBusyReason, isExternalMachineBusy } from "../../state/hardwareStatus.js";
import { pressEstop } from "../../shared/job/usePageEstop.js";
import { runExclusive } from "../../shared/engrave/workbenchParams.js";
import {
  buildTestBurnConfirmDialog,
  buildTestBurnShowConfirmArgs,
  formatEstimatedDuration,
  friendlySendOutcome,
} from "./testBurnDialog.js";
import {
  ACTIVE_TEST_BURN_STORAGE_KEY,
  DEFAULT_LIMITS,
  EMPTY_OBJ,
  RUNNING_STATUSES,
  buildStoredTestBurnEntry,
  extractPreviewGcodeSha,
  writeStoredTestBurn,
} from "./testBurnSession.js";
import { useTestBurnPolling } from "./testBurnPolling.js";
import { useTestBurnPreview } from "./testBurnPreview.js";
import { useTestBurnCellSave } from "./testBurnCellSave.js";

export { ACTIVE_TEST_BURN_STORAGE_KEY, buildTestBurnConfirmDialog, formatEstimatedDuration };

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
    startMatrixBusy,
    applySendOutcome,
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

  const handleStopMatrix = async () => {
    const { sent, message } = await pressEstop();
    setMatrixStatus(sent
      ? `${message}。软件停止不等于断电，请到机器旁确认；必要时按实体急停。`
      : `${message}。请立即按机器实体急停按钮！`);
  };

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

  const {
    startMatrixPolling,
    restoreFromStorage,
    clearActiveSession,
  } = useTestBurnPolling({
    restoreActive,
    lab,
    labWorkAreaSig,
    labMotionSig,
    labFillSig,
    currentTargetKey,
    currentWizardContextSig,
    mountedRef,
    matrixPollRef,
    matrixSendStateRef,
    matrixPreviewRef,
    indeterminateIdsRef,
    postJsonRef,
    startJobPollingRef,
  });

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

  const {
    handleGenerateMatrix,
    generateWizardPattern,
    handleExportMatrixGcode,
  } = useTestBurnPreview({
    material,
    thickness,
    materials,
    lab,
    labWorkAreaSig,
    labMotionSig,
    labFillSig,
    currentTargetKey,
    currentMatrixSig,
    currentWizardContextSig,
    effectiveWorkspaceLimits,
    isCurrentTargetConnected,
    labMotionPayload,
    restoreActive,
    labConnectionFormRef,
    postJsonRef,
    mountedRef,
    matrixPollRef,
    matrixBusyRef,
    matrixIdRef,
    matrixPreviewRef,
    matrixStaleRef,
  });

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
        const activeSha = extractPreviewGcodeSha(activePreview);
        const requireRepeatCheck =
          indeterminateIdsRef.current.has(activeId)
          || Boolean(activeSha && indeterminateIdsRef.current.has(activeSha));
        const confirmArgs = buildTestBurnShowConfirmArgs({
          preview: activePreview,
          material,
          thickness,
          mode: matrixMode,
          targetLabel: built.targetLabel,
          safetyWarning,
          sendWarnings: matrixSendStateRef.current?.warnings,
          dryRunStatus: dryRunStatusRef.current,
          requireRepeatCheck,
          structuredDialog,
        });
        const confirmed = await showConfirm(confirmArgs.message, confirmArgs.options);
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
          writeStoredTestBurn(
            buildStoredTestBurnEntry({
              calibrationId: activeId,
              preview: activePreview,
              material,
              thickness,
              mode: matrixMode,
              testType: matrixTestType,
              running: true,
            }),
          );
        };

        matrixBusyRef.current = true;
        startMatrixBusy(`正在连接 ${built.targetLabel} 并准备试刻…`);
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
            startMatrixPolling(activeId, {
              persist: restoreActive,
              launchId,
              awaitingLaunch: outcome.kind === "unknown",
            });
            persistRunning();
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
          // 请求可能已发出：与 status 0 一样按“结果未知”持续按启动编号核实，绝不报失败
          const outcome = friendlySendOutcome(matrixSendOutcome({ ok: false, status: 0, data: null }, built));
          matrixBusyRef.current = false;
          applySendOutcome(outcome);
          startMatrixPolling(activeId, {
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

  const { handleSaveBestCell } = useTestBurnCellSave({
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
    matrixPreviewRef,
    matrixIdRef,
    savingCellRef,
    askSaveTargetRef,
    postJsonRef,
    onSelectModeAfterSaveRef,
    onWizardChangeRef,
    machineRef,
    onReloadLibraryRef,
  });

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
