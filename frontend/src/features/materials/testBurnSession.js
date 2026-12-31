import { matrixInputSignature, powerScaleToPercent } from "./materialLabState.js";
import { formatEstimatedDuration } from "./testBurnDialog.js";

export const ACTIVE_TEST_BURN_STORAGE_KEY = "moss.activeTestBurn.v1";

export const RUNNING_STATUSES = new Set(["pending", "preparing", "sending", "running", "awaiting_completion"]);

/**
 * 试刻弹层顶部状态提示显隐判定（纯结构化，默认显示，严禁匹配中文文案）：
 * - 拿不到明确结构化状态时一律显示；
 * - 任何停止、断联、失败、未知状态、警告或手工文案一律显示；
 * - 仅在结构化状态明确是“无需重复展示的正常进行中 / 正常就绪 / 已读卡完成”时隐藏。
 */
export function shouldShowTestBurnStatusWarn({
  step = 0,
  matrixStatus = "",
  matrixStatusKind = "",
  matrixSendState = null,
  hasCardReading = false,
} = {}) {
  const text = String(matrixStatus || "").trim();
  if (!text || step === 3) return false;

  const sendStatus = String(matrixSendState?.status || "").trim();
  const hasSendIssue = Boolean(
    matrixSendState?.connectionLost
    || matrixSendState?.awaitingLaunch
    || matrixSendState?.error
    || matrixSendState?.indeterminate
    || (Array.isArray(matrixSendState?.warnings) && matrixSendState.warnings.length > 0)
    || sendStatus === "cancelled"
    || sendStatus === "failed"
    || sendStatus === "unknown",
  );
  if (hasSendIssue) return true;

  if (step === 1) {
    const isCleanRunning =
      matrixStatusKind === "sending_normal"
      && RUNNING_STATUSES.has(sendStatus);
    return !isCleanRunning;
  }

  if (step === 2) {
    if (matrixStatusKind === "preview_ready" && !sendStatus) return false;
    if (matrixStatusKind === "completed" && sendStatus === "completed" && hasCardReading) return false;
  }

  return true;
}

/** 试刻弹层顶部提示条色调（纯结构化判定，不匹配中文文案）。 */
export function resolveTestBurnStatusTone({ matrixStatusKind = "", matrixSendState = null } = {}) {
  const sendStatus = String(matrixSendState?.status || "").trim();
  const isError = Boolean(
    matrixSendState?.connectionLost
    || matrixSendState?.error
    || matrixSendState?.indeterminate
    || sendStatus === "cancelled"
    || sendStatus === "failed"
    || sendStatus === "unknown"
    || matrixStatusKind === "error"
    || matrixStatusKind === "alert",
  );
  return isError ? "error" : "info";
}

/**
 * 试刻第 3 步底栏唯一主保存按钮的纯判定（严格互斥，绝不把读卡推荐和手动选格混存）：
 * - 历史卡模式或已切到读卡方式且有读卡结果：只保存读卡推荐；
 * - 否则：只保存手动选中的格子。
 */
export function resolveTestBurnStep2SaveAction({
  historyMode = false,
  isCardTest = false,
  pickMode = "manual",
  hasCardReading = false,
  cardCanSave = false,
  cardNothingChecked = false,
  cardSaving = false,
  cardSaveLabels = [],
  pickedCellIndex = null,
  manualSaving = false,
  readOnly = false,
} = {}) {
  const effectiveMode = historyMode
    ? "card"
    : (isCardTest && hasCardReading && pickMode === "card")
      ? "card"
      : "manual";

  if (effectiveMode === "card") {
    if (!hasCardReading || !cardCanSave) {
      return {
        mode: "card",
        visible: false,
        disabled: true,
        busy: false,
        label: "保存读卡推荐",
        testId: "card-read-save-btn",
      };
    }
    const suffix = cardSaveLabels.length > 0 ? `（${cardSaveLabels.join("、")}）` : "";
    return {
      mode: "card",
      visible: true,
      disabled: Boolean(cardNothingChecked || cardSaving),
      busy: Boolean(cardSaving),
      label: cardSaving ? "保存中…" : `保存读卡推荐${suffix}`,
      testId: "card-read-save-btn",
    };
  }

  const cellNum = pickedCellIndex != null ? pickedCellIndex + 1 : null;
  return {
    mode: "manual",
    visible: true,
    disabled: Boolean(cellNum == null || readOnly || manualSaving),
    busy: Boolean(manualSaving),
    label: manualSaving
      ? "保存中…"
      : cellNum != null
        ? `保存选中的第 #${cellNum} 格`
        : "保存选中的格子",
    testId: "test-burn-save-cell-btn",
  };
}
export const DEFAULT_LIMITS = Object.freeze({ x_travel_mm: 100, y_travel_mm: 100 });
export const EMPTY_OBJ = Object.freeze({});

export function readStoredTestBurn(storage = globalThis.sessionStorage) {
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

export function writeStoredTestBurn(entry, storage = globalThis.sessionStorage) {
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

export function buildStoredTestBurnEntry({
  calibrationId,
  preview,
  material,
  thickness,
  mode,
  testType,
  running = false,
}) {
  return {
    calibrationId,
    material: preview?.material || material,
    thickness: preview?.surface_entry
      ? "surface"
      : String(preview?.thickness_mm ?? thickness),
    mode,
    testType: preview?.test_type || testType,
    running: Boolean(running),
  };
}

export function extractPreviewGcodeSha(preview, fallbackResult = null) {
  return String(
    preview?.confirmation_snapshot?.gcode_sha256
    || preview?.artifacts?.gcode_sha256
    || preview?.gcode_sha256
    || fallbackResult?.gcode_sha256
    || "",
  ).trim();
}

export function resolveMatrixExportTarget(preview, id) {
  const gcodeFile = preview?.gcode_file || preview?.artifacts?.gcode_file;
  const url = preview?.web?.gcode_download_url
    || (gcodeFile ? `/preview?path=${encodeURIComponent(gcodeFile)}&download=1` : "");
  return {
    url,
    filename: gcodeFile || `${id || "calibration"}.gcode`,
  };
}

export function buildMatrixPreviewReadyStatus(resData, modeLabel) {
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
        : `${modeLabel}试刻格子`;
  return `${generatedLabel}准备好了（${resData.cell_count || 0} 格${sizeStr}${estText && estText !== "未知" ? `，${estText}` : ""}），放好材料就能开始${warnStr}`;
}

export function buildWizardPreviewReadyStatus(record) {
  const estText = record.time_estimate ? formatEstimatedDuration(record.time_estimate) : "";
  const warnList = Array.isArray(record.warnings)
    ? record.warnings.filter((w) => typeof w === "string" && w.trim())
    : [];
  const warnStr = warnList.length > 0 ? `；注意：${warnList.join("；")}` : "";
  return `测试方块准备好了（${record.cell_count || 0} 块，${Number(record.width_mm || 0).toFixed(0)}×${Number(record.height_mm || 0).toFixed(0)} mm${estText && estText !== "未知" ? `，${estText}` : ""}），放好材料就能开始${warnStr}`;
}

/** 将 `/api/material-lab/status` 返回的后端记录归一化为可恢复的预览与发送状态。 */
export function buildRestoredTestBurnState({ rec, stored, defaults, context }) {
  const calibrationId = rec.calibration_id || stored.calibrationId;
  const recMode = rec.laser_mode === "cut"
    ? "cut"
    : rec.engraving_mode === "outline"
      ? "outline"
      : "raster";
  const sr = rec.send_result || null;
  const recStatus = sr?.status || rec.status || "";
  const running = RUNNING_STATUSES.has(recStatus) || sr?.running === true;
  const runningStatus = `已接上正在进行的试刻（${sr?.lines_sent || 0} / ${sr?.total_lines || 0} 行）…`;
  const previewGenerated = {
    calibrationId,
    preview: rec,
    matrixSignature: matrixInputSignature({
      material: rec.material || stored.material,
      thickness: rec.surface_entry ? "surface" : String(rec.thickness_mm ?? stored.thickness),
      mode: recMode,
      rows: rec.rows || defaults.matrixRows,
      cols: rec.columns || defaults.matrixCols,
      powerMin: rec.power_min ?? defaults.matrixPowerMin,
      powerMax: rec.power_max ?? defaults.matrixPowerMax,
      speedMin: rec.speed_min ?? defaults.matrixSpeedMin,
      speedMax: rec.speed_max ?? defaults.matrixSpeedMax,
      testType: rec.test_type || stored.testType || "card",
      xAxis: rec.x_axis || defaults.matrixXAxis,
      yAxis: rec.y_axis || defaults.matrixYAxis,
      intervalMin: rec.interval_min_mm ?? defaults.matrixIntervalMin,
      intervalMax: rec.interval_max_mm ?? defaults.matrixIntervalMax,
      intervalCount: rec.columns || defaults.matrixIntervalCount,
      passesMin: rec.passes_min ?? defaults.matrixPassesMin,
      passesMax: rec.passes_max ?? defaults.matrixPassesMax,
      labels: rec.labels?.enabled ?? defaults.matrixLabels,
      laserClass: rec.laser_class || defaults.matrixLaserClass,
      workArea: context.labWorkAreaSig,
      motionSig: context.labMotionSig,
      fillSig: context.labFillSig,
      targetKey: context.currentTargetKey,
    }),
    wizardContextSig: rec.wizard_pattern ? context.currentWizardContextSig : "",
    status: running
      ? runningStatus
      : recStatus === "completed"
        ? "刻好了，挑一格最好看的"
        : "已恢复上次生成的试刻记录",
  };
  const sendOutcome = sr || recStatus
    ? {
        kind: running ? "sending" : recStatus || "prepared",
        sendState: {
          status: running ? (recStatus || "sending") : recStatus,
          lines_sent: sr?.lines_sent ?? 0,
          total_lines: sr?.total_lines ?? 0,
          target: sr?.target,
          error: sr?.error,
        },
        status: running
          ? runningStatus
          : recStatus === "completed"
            ? "刻好了，挑一格最好看的"
            : undefined,
      }
    : null;
  return { calibrationId, running, previewGenerated, sendOutcome };
}

/** 解析选格保存所绑定的测试记录元数据（始终取测试记录里的材料、厚度与用途，不用当前选中项）。 */
export function resolveSaveBestCellMeta({ activePreview, cellIndex, material, thickness, matrixMode }) {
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
  return {
    cellNumber,
    targetMat,
    targetThick,
    targetLaserMode,
    targetEngravingMode,
    targetUiMode,
    cell,
  };
}

export function buildSaveBestCellRequest({
  activeId,
  activePreview,
  cellNumber,
  targetMat,
  targetThick,
  targetLaserMode,
  targetEngravingMode,
  saveTo,
  machineTarget,
}) {
  return {
    calibration_id: activeId,
    cell_number: cellNumber,
    material: targetMat,
    ...(activePreview?.surface_entry ? { surface: true } : { thickness_mm: targetThick }),
    laser_mode: targetLaserMode,
    engraving_mode: targetEngravingMode,
    ...(saveTo && machineTarget ? { save_to: saveTo, target: machineTarget } : {}),
  };
}

export function formatSaveBestCellSuccessStatus({ cellNumber, targetMat, thickDesc, saveTo, machineLabel }) {
  if (saveTo === "machine") {
    return `已把第 ${cellNumber} 格存给这台机器（${machineLabel}）的「${targetMat} ${thickDesc}」`;
  }
  if (saveTo === "both") {
    return `已把第 ${cellNumber} 格同时存给这台机器和「${targetMat} ${thickDesc}」通用推荐`;
  }
  return `已把第 ${cellNumber} 格存为「${targetMat} ${thickDesc}」通用推荐`;
}

export function buildSaveBestCellWizardNote({ wizardStep, cell, cellNumber }) {
  return wizardStep === "interval"
    ? `线距 ${cell.line_interval_mm ?? "-"} mm（#${cellNumber}）`
    : `功率 ${cell.power != null ? `${powerScaleToPercent(cell.power)}%（S${cell.power}）` : "-"} · 速度 ${cell.speed ?? "-"} mm/min（#${cellNumber}）`;
}
