import { useCallback } from "react";
import { apiFetch } from "../../api/client.js";
import { showAlert } from "../../ui/appDialog.js";
import { drawConnectionPayload } from "../../shared/engrave/drawConnection.js";
import { exportFile, savedMessage } from "../../shared/lib/saveFile.js";
import {
  buildMatrixPreviewPayload,
  checkMatrixFitsWorkspace,
  estimateMatrixDimensionsMm,
  matrixInputSignature,
  resolveMatrixModeParams,
} from "./materialLabState.js";
import {
  buildMatrixPreviewReadyStatus,
  buildStoredTestBurnEntry,
  buildWizardPreviewReadyStatus,
  resolveMatrixExportTarget,
  writeStoredTestBurn,
} from "./testBurnSession.js";

/**
 * 试刻与向导校准图案的生成预览与 G-code 导出子 Hook（只生成与导出，绝不出光）。
 */
export function useTestBurnPreview({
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
}) {
  const {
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
    setMatrixStatus,
    setMatrixBusy,
    startMatrixBusy,
    finishMatrixBusy,
    applyPreviewGenerated,
  } = lab;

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
        matrixBusyRef.current = false;
        applyPreviewGenerated({
          calibrationId: resData.calibration_id,
          preview: resData,
          matrixSignature: sigSnapshot,
          wizardContextSig: "",
          status: buildMatrixPreviewReadyStatus(resData, modeInfo.label),
        });
        matrixIdRef.current = resData.calibration_id;
        matrixPreviewRef.current = resData;
        matrixStaleRef.current = false;
        if (restoreActive) {
          writeStoredTestBurn(
            buildStoredTestBurnEntry({
              calibrationId: resData.calibration_id,
              preview: resData,
              material: targetMaterial,
              thickness: targetThickness,
              mode: targetMode,
              testType: targetTestType,
              running: false,
            }),
          );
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
    labConnectionFormRef,
    postJsonRef,
    matrixPollRef,
    matrixBusyRef,
    matrixIdRef,
    matrixPreviewRef,
    matrixStaleRef,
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
          matrixBusyRef.current = false;
          applyPreviewGenerated({
            calibrationId: record.calibration_id,
            preview: record,
            matrixSignature: currentMatrixSig,
            wizardContextSig: wizardCtxSnapshot,
            status: buildWizardPreviewReadyStatus(record),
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
      labConnectionFormRef,
      postJsonRef,
      mountedRef,
      matrixPollRef,
      matrixBusyRef,
      matrixIdRef,
      matrixPreviewRef,
      matrixStaleRef,
    ],
  );

  const handleExportMatrixGcode = useCallback(async () => {
    const { url, filename } = resolveMatrixExportTarget(matrixPreviewRef.current, matrixIdRef.current);
    if (!url) return;
    try {
      const response = await apiFetch(url);
      if (!response.ok) {
        throw new Error(`读取标定刀路失败（HTTP ${response.status}）`);
      }
      const blob = await response.blob();
      const saved = await exportFile(blob, filename, "标定矩阵 G-code ");
      setMatrixStatus(savedMessage("标定矩阵 G-code ", saved));
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      showAlert(msg, { title: "导出标定 G-code 失败", tone: "error" });
    }
  }, [setMatrixStatus, matrixPreviewRef, matrixIdRef]);

  return {
    handleGenerateMatrix,
    generateWizardPattern,
    handleExportMatrixGcode,
  };
}
