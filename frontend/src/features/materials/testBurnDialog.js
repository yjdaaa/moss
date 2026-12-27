import { launchIndeterminateMessage, launchNotStartedMessage } from "../../shared/job/approvalJobMonitor.js";
import { formatDryRunConfirmNotice } from "../../shared/device/laserBenchPrompt.js";
import { defaultSelectCellSaveTarget, machineMaterialModeLabel } from "../../shared/materials/machineMaterials.js";
import {
  buildMatrixConfirmPrompt,
  laserClassLabel,
  powerScaleToPercent,
  resolveMatrixModeParams,
} from "./materialLabState.js";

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

export function friendlyWizardPatternLine(preview) {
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

export function friendlySendOutcome(outcome) {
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

export function friendlyPollOutcome(outcome, job, res, { isWizard = false } = {}) {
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

/** 根据结构化/经典对话框模式生成传给 `showConfirm` 的参数包。 */
export function buildTestBurnShowConfirmArgs({
  preview,
  material,
  thickness,
  mode,
  targetLabel,
  safetyWarning,
  sendWarnings,
  dryRunStatus,
  requireRepeatCheck,
  structuredDialog,
}) {
  const dialog = buildTestBurnConfirmDialog({
    preview,
    material: preview?.wizard_pattern ? preview.material || material : material,
    thickness: preview?.wizard_pattern
      ? String(preview.thickness_mm ?? thickness)
      : thickness,
    mode: preview?.wizard_pattern
      ? (preview.laser_mode === "cut" ? "cut" : "raster")
      : mode,
    targetLabel,
    safetyWarning,
    sendWarnings,
    dryRunStatus,
    requireRepeatCheck,
  });
  return {
    message: structuredDialog ? dialog.message : dialog.legacyMessage,
    options: structuredDialog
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
  };
}

/** 构造选格保存目标选择弹窗参数（这台机器 / 通用推荐 / 两边都存）。 */
export function buildSaveBestCellDialogOptions({
  cellNumber,
  targetMat,
  targetThick,
  targetUiMode,
  cell,
  activePreview,
  machineLabel,
}) {
  const thickLabel = activePreview?.surface_entry ? "表面通用" : `${targetThick} mm`;
  const modeLabel = machineMaterialModeLabel(targetUiMode);
  const cellSummary = cell.power != null && cell.speed != null
    ? `功率 ${powerScaleToPercent(cell.power)}% · 速度 ${cell.speed} mm/min · ${cell.passes ?? 1} 遍`
    : "";
  return {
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
  };
}
