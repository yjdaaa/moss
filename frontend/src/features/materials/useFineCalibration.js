import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getJson, postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import {
  buildPatternPreviewPayload,
  kerfFromMeasurement,
  markWizardStep,
  mergeScanOffsetTable,
  overscanSuggestion,
  patternSaveTarget,
  readWizardState,
  scanOffsetRowsFromMeasurements,
  stepRecord,
  timeCalibrationSummary,
  wizardMaterialKey,
  wizardPatternMatchesSelection,
  wizardProgress,
  wizardStepsForThickness,
  writeWizardState,
} from "./calibrationWizard.js";
import { readUnifiedConnection } from "../../shared/device/deviceConnection.js";
import {
  dispatchTimeCalibrationChanged,
  machineMotionPayload,
  mergeWriteFillSettings,
  rasterScanPayload,
  readFillSettings,
  readMachineMotion,
} from "../../shared/materials/fillOptions.js";
import {
  canEditMachineProfiles,
  isMachineProfilesHydrated,
  readFillSettingsWithMachineCalibration,
  saveTargetMachineCalibration,
} from "../../shared/device/machineProfileSync.js";
import { notifyMaterialsUpdated } from "../../shared/materials/materialSelectState.js";

/**
 * 精细校准（来回对齐 / 两头多走 / 切缝补偿 / 工时校准）业务逻辑 hook（material.md §3.7）。
 * - 扫描偏移表与机器加速度存进机器档案（`saveTargetMachineCalibration`）；
 * - 过扫描与切缝补偿按 `patternSaveTarget` 写回**生成测试图案时的来源条目**，不是当前选中的材料条目；
 * - 每次写回后同步更新 `wizard` 进度并持久化。
 */
export function useFineCalibration({
  wizard: controlledWizard = null,
  onWizardChange = null,
  material = "",
  thickness = "",
  readOnly = false,
  connectionForm = null,
  patternPreview = null,
  onGeneratePattern = null,
  activeStep = "",
} = {}) {
  const [innerWizard, setInnerWizard] = useState(() => readWizardState());
  const wizard = controlledWizard ?? innerWizard;

  const onWizardChangeRef = useRef(onWizardChange);
  const onGeneratePatternRef = useRef(onGeneratePattern);
  const connectionFormRef = useRef(connectionForm);
  onWizardChangeRef.current = onWizardChange;
  onGeneratePatternRef.current = onGeneratePattern;
  connectionFormRef.current = connectionForm;

  const updateWizard = useCallback((next) => {
    if (onWizardChangeRef.current) {
      onWizardChangeRef.current(next);
    } else {
      setInnerWizard(next);
      writeWizardState(next);
    }
  }, []);

  const materialKey = wizardMaterialKey(material, thickness);
  const visibleSteps = useMemo(() => wizardStepsForThickness(thickness), [thickness]);
  const progress = useMemo(() => wizardProgress(wizard, materialKey), [wizard, materialKey]);

  const [speedsText, setSpeedsText] = useState("");
  const [measured, setMeasured] = useState({});
  const [overscanAnswer, setOverscanAnswer] = useState("");
  const [overscanNext, setOverscanNext] = useState("");
  const [kerfMeasured, setKerfMeasured] = useState("");
  const [timeStatus, setTimeStatus] = useState(null);
  const [note, setNote] = useState("");

  const [prevMaterialKey, setPrevMaterialKey] = useState(materialKey);
  if (prevMaterialKey !== materialKey) {
    setPrevMaterialKey(materialKey);
    setSpeedsText("");
    setMeasured({});
    setOverscanAnswer("");
    setOverscanNext("");
    setKerfMeasured("");
    setNote("");
  }

  const refreshTimeStatus = useCallback(async () => {
    const res = await getJson("/api/time-calibration");
    if (res.ok && res.data?.success) {
      setTimeStatus(res.data.result);
      return res.data.result;
    }
    return null;
  }, []);

  useEffect(() => {
    if (activeStep !== "time" && activeStep !== "all") return undefined;
    let cancelled = false;
    getJson("/api/time-calibration").then((res) => {
      if (!cancelled && res.ok && res.data?.success) setTimeStatus(res.data.result);
    });
    return () => {
      cancelled = true;
    };
  }, [activeStep]);

  const mark = useCallback(
    (id, status, stepNote = "") => {
      const next = markWizardStep(wizard, id, status, { materialKey, note: stepNote });
      updateWizard(next);
      setNote("");
      return next;
    },
    [wizard, materialKey, updateWizard],
  );

  const matchingPatternFor = useCallback(
    (stepId) =>
      patternPreview?.wizard_pattern
      && patternPreview.test_type === stepId
      && wizardPatternMatchesSelection(patternPreview, material, thickness)
        ? patternPreview
        : null,
    [patternPreview, material, thickness],
  );

  const generatePattern = useCallback(
    async (testType, { speedsOverride = null } = {}) => {
      const targetConn = connectionFormRef.current || readUnifiedConnection();
      const settings = readFillSettingsWithMachineCalibration(readFillSettings, targetConn);
      const fill = testType === "overscan" ? rasterScanPayload(settings) : null;
      if (fill?.error) {
        setNote(`填充设置有误：${fill.error}`);
        return null;
      }
      const rawSpeeds = speedsOverride != null ? speedsOverride : speedsText;
      const speeds = String(rawSpeeds || "").split(/[,，\s]+/).filter(Boolean);
      const built = buildPatternPreviewPayload({
        testType,
        material,
        thickness,
        speeds: speeds.length ? speeds : null,
        fillOptions: fill?.fill_options || null,
        motion: machineMotionPayload(settings, readMachineMotion(targetConn)),
      });
      if (built.error) {
        setNote(built.error);
        return null;
      }
      const record = await onGeneratePatternRef.current?.(built.payload);
      if (record) {
        setMeasured({});
        setNote("测试方块准备好了（还没出光）。确认材料放好后就能开始试刻。");
      }
      return record || null;
    },
    [speedsText, material, thickness],
  );

  const saveLayer = useCallback(
    async (pattern, body, okText) => {
      if (readOnly) return false;
      const target = patternSaveTarget(pattern, thickness);
      const res = await postJson("/api/material-lab/manage", {
        action: "save_layer_options",
        material: pattern?.material || material,
        ...target.request,
        merge: true,
        ...body,
      });
      if (res.ok && res.data?.success) {
        notifyMaterialsUpdated();
        setNote(target.note ? `${okText}${target.note}` : okText);
        return true;
      }
      showAlert(res.data?.result || res.error || "保存失败", { title: "保存到材料库失败", tone: "error" });
      return false;
    },
    [readOnly, thickness, material],
  );

  const saveScanOffsets = useCallback(
    async (patternOverride = null) => {
      if (readOnly) return false;
      const pattern = patternOverride || matchingPatternFor("scan_offset");
      const cells = Array.isArray(pattern?.cells) ? pattern.cells : [];
      const parsed = scanOffsetRowsFromMeasurements(
        cells.map((c) => ({ speed: c.speed, measured: measured[c.speed] })),
      );
      if (parsed.error) {
        setNote(parsed.error);
        return false;
      }
      const targetConn = connectionFormRef.current || readUnifiedConnection();
      const settings = readFillSettingsWithMachineCalibration(readFillSettings, targetConn);
      const table = mergeScanOffsetTable(settings.scanOffsetTable, parsed.rows);
      const nextSettings = { ...settings, scanOffsetTable: table };
      if (canEditMachineProfiles()) {
        const saved = await saveTargetMachineCalibration(nextSettings, targetConn);
        if (!saved.ok && !saved.skipped) {
          showAlert(saved.error || "保存扫描偏移表失败", { title: "保存扫描偏移表失败", tone: "error" });
          return false;
        }
        if (isMachineProfilesHydrated()) {
          mergeWriteFillSettings({ accelerationMmS2: "", scanOffsetMm: "0", scanOffsetTable: [] });
        }
      } else if (!isMachineProfilesHydrated()) {
        mergeWriteFillSettings({ scanOffsetTable: table });
      }
      mark("scan_offset", "done", `偏移表 ${parsed.rows.map((r) => `${r.speed}→${r.offset}`).join("，")}`);
      return true;
    },
    [readOnly, matchingPatternFor, measured, mark],
  );

  /**
   * 手工保存单一扫描偏移、偏移表或加速度（供新版“更多”承接现有手动设置能力）。
   */
  const saveManualMachineCalibration = useCallback(
    async ({ scanOffsetMm = undefined, accelerationMmS2 = undefined, scanOffsetTable = undefined } = {}) => {
      if (readOnly) return { ok: false, error: "只读客户端不能修改机器参数" };
      const targetConn = connectionFormRef.current || readUnifiedConnection();
      const settings = readFillSettingsWithMachineCalibration(readFillSettings, targetConn);
      const nextSettings = {
        ...settings,
        ...(scanOffsetMm !== undefined ? { scanOffsetMm: String(scanOffsetMm) } : {}),
        ...(accelerationMmS2 !== undefined ? { accelerationMmS2: String(accelerationMmS2) } : {}),
        ...(scanOffsetTable !== undefined ? { scanOffsetTable } : {}),
      };
      if (canEditMachineProfiles()) {
        const saved = await saveTargetMachineCalibration(nextSettings, targetConn);
        if (!saved.ok && !saved.skipped) {
          return { ok: false, error: saved.error || "保存机器校准参数失败" };
        }
        if (isMachineProfilesHydrated()) {
          mergeWriteFillSettings({ accelerationMmS2: "", scanOffsetMm: "0", scanOffsetTable: [] });
        }
      } else if (!isMachineProfilesHydrated()) {
        mergeWriteFillSettings({
          ...(scanOffsetMm !== undefined ? { scanOffsetMm: String(scanOffsetMm) } : {}),
          ...(accelerationMmS2 !== undefined ? { accelerationMmS2: String(accelerationMmS2) } : {}),
          ...(scanOffsetTable !== undefined ? { scanOffsetTable } : {}),
        });
      }
      setNote("已保存机器扫描偏移与加速度设置");
      return { ok: true };
    },
    [readOnly],
  );

  const saveOverscan = useCallback(
    async (patternOverride = null, valueOverride = null) => {
      const pattern = patternOverride || matchingPatternFor("overscan");
      const rawVal = valueOverride != null ? valueOverride : overscanNext;
      const value = Number(rawVal);
      if (!Number.isFinite(value) || value < 0 || value > 20) {
        setNote("过扫描须在 0 ~ 20 mm 之间");
        return false;
      }
      const label = `${pattern?.material || material || "未选材料"} · ${thickness === "surface" ? "表面通用" : `${thickness || "-"}mm`}`;
      const ok = await saveLayer(
        pattern,
        { laser_mode: "engrave", engraving_mode: "raster", fill_options: { overscan_mm: value } },
        `已把过扫描 ${value} mm 存进材料库「${label} 光栅」，可再生成一次检查确认`,
      );
      if (ok) setOverscanAnswer("");
      return ok;
    },
    [matchingPatternFor, overscanNext, material, thickness, saveLayer],
  );

  const saveKerf = useCallback(
    async (patternOverride = null, measuredOverride = null) => {
      const pattern = patternOverride || matchingPatternFor("kerf");
      const rawVal = measuredOverride != null ? measuredOverride : kerfMeasured;
      const result = kerfFromMeasurement(pattern?.square_mm ?? 20, rawVal);
      if (result.error) {
        setNote(result.error);
        return false;
      }
      const label = `${pattern?.material || material || "未选材料"} · ${thickness === "surface" ? "表面通用" : `${thickness || "-"}mm`}`;
      const ok = await saveLayer(
        pattern,
        { laser_mode: "cut", cut_options: { kerf_mm: result.kerfMm } },
        `已把切缝补偿 ${result.kerfMm} mm 存进材料库「${label} 切割」`,
      );
      if (ok) mark("kerf", "done", `切缝宽 ${result.widthMm} mm，补偿 ${result.kerfMm} mm`);
      return ok;
    },
    [matchingPatternFor, kerfMeasured, material, thickness, saveLayer, mark],
  );

  const resetTime = useCallback(async () => {
    if (readOnly) return false;
    const ok = await showConfirm("清除所有机器的工时校准记录？之后的预估回到按加速度模型计算。", {
      title: "清除工时校准",
      confirmText: "清除",
      cancelText: "取消",
      tone: "warning",
    });
    if (!ok) return false;
    const res = await postJson("/api/time-calibration", { action: "reset" });
    if (res.ok && res.data?.success) {
      setTimeStatus(res.data.result);
      dispatchTimeCalibrationChanged({ action: "reset", status: res.data.result });
      return true;
    }
    showAlert(res.data?.result || res.error || "清除工时校准失败", { title: "清除失败", tone: "error" });
    return false;
  }, [readOnly]);

  const getStepRecord = useCallback(
    (stepId) => stepRecord(wizard, stepId, materialKey),
    [wizard, materialKey],
  );

  return {
    wizard,
    updateWizard,
    materialKey,
    visibleSteps,
    progress,
    getStepRecord,
    mark,
    speedsText,
    setSpeedsText,
    measured,
    setMeasured,
    overscanAnswer,
    setOverscanAnswer,
    overscanNext,
    setOverscanNext,
    kerfMeasured,
    setKerfMeasured,
    timeStatus,
    timeSummary: timeCalibrationSummary(timeStatus),
    refreshTimeStatus,
    note,
    setNote,
    matchingPatternFor,
    generatePattern,
    saveScanOffsets,
    saveManualMachineCalibration,
    saveOverscan,
    saveKerf,
    resetTime,
    kerfFromMeasurement,
    overscanSuggestion,
  };
}
