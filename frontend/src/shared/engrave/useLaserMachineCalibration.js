import { useCallback, useEffect, useRef, useState } from "react";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { readFramingShape } from "../job/aiPreviewState.js";
import {
  connectionTargetKey,
  MACHINE_MOTION_EVENT,
  readWorkspaceLimitsStore,
  resolveWorkspaceLimitsForTarget,
  WORKSPACE_LIMITS_EVENT,
} from "../device/deviceConnection.js";
import {
  applyMaterialLayer,
  diffFillSettingsPatch,
  localSettingsPatchToStore,
  machineMotionPayload,
  materialLayerFromRecommendation,
  materialLayerPayload,
  materialLayerSaveRequest,
  mergeWriteFillSettings,
  normalizeFillSettings,
  readFillSettings,
  readMachineMotionStore,
  resolveMachineMotionForTarget,
  subscribeFillSettingsUpdated,
} from "../materials/fillOptions.js";
import {
  applyMachineCalibrationToFillSettings,
  canEditMachineProfiles,
  FRAMING_SHAPE_EVENT,
  getRuntimeMachineState,
  isMachineCalibrationChanged,
  isMachineProfilesHydrated,
  MACHINE_PROFILE_EVENT,
  readFillSettingsWithMachineCalibration,
  resetManualWorkspaceLimits,
  saveFramingShapeSetting,
  saveTargetMachineCalibration,
} from "../device/machineProfileSync.js";
import { notifyMaterialsUpdated } from "../materials/materialSelectState.js";

/**
 * 雕刻工作台（HomePage）与创作画板（DrawPage）共用的机器行程、运动参数、扫描校准、
 * 走边框形状与材料库图层设置同步 Hook（r78 / r40 收拢去重）。
 */
export function useLaserMachineCalibration(target) {
  const targetRef = useRef(target);
  targetRef.current = target;

  const [fillSettings, rawSetFillSettings] = useState(() =>
    readFillSettingsWithMachineCalibration(readFillSettings, target),
  );
  const [materialLayer, setMaterialLayer] = useState(null);
  const [materialApplied, rawSetMaterialApplied] = useState([]);
  const fillSettingsRef = useRef(fillSettings);
  const materialAppliedRef = useRef(materialApplied);
  const lastSyncedLocalFillRef = useRef(readFillSettings());
  const writingLocalFillRef = useRef(false);
  fillSettingsRef.current = fillSettings;
  materialAppliedRef.current = materialApplied;

  const setFillSettings = useCallback((nextOrUpdater) => {
    const resolved = typeof nextOrUpdater === "function"
      ? nextOrUpdater(fillSettingsRef.current)
      : nextOrUpdater;
    fillSettingsRef.current = resolved;
    rawSetFillSettings(resolved);
  }, []);

  const setMaterialApplied = useCallback((next) => {
    materialAppliedRef.current = next;
    rawSetMaterialApplied(next);
  }, []);

  const materialLayerKeyRef = useRef("");
  const calibrationSaveTimerRef = useRef(null);
  const pendingCalibrationRef = useRef(null);

  const flushPendingCalibration = useCallback(() => {
    if (calibrationSaveTimerRef.current !== null) {
      clearTimeout(calibrationSaveTimerRef.current);
      calibrationSaveTimerRef.current = null;
    }
    const pending = pendingCalibrationRef.current;
    pendingCalibrationRef.current = null;
    if (!pending) return;
    void saveTargetMachineCalibration(pending.settings, pending.target).then((res) => {
      if (!res.ok && !res.skipped) {
        void showAlert(res.error || "保存机器校准参数失败", { title: "机器校准参数未保存", tone: "warning" });
      }
    });
  }, []);

  const updateFillSettings = useCallback(
    (next) => {
      const prev = fillSettingsRef.current;
      const normalizedNext = normalizeFillSettings(next);
      fillSettingsRef.current = normalizedNext;
      rawSetFillSettings(normalizedNext);
      const patch = localSettingsPatchToStore(prev, normalizedNext, materialAppliedRef.current);
      if (isMachineProfilesHydrated()) {
        delete patch.accelerationMmS2;
        delete patch.scanOffsetMm;
        delete patch.scanOffsetTable;
      }
      if (Object.keys(patch).length > 0) {
        writingLocalFillRef.current = true;
        try {
          lastSyncedLocalFillRef.current = mergeWriteFillSettings(patch);
        } finally {
          writingLocalFillRef.current = false;
        }
      }
      if (isMachineCalibrationChanged(prev, normalizedNext) && canEditMachineProfiles()) {
        pendingCalibrationRef.current = { settings: normalizedNext, target: targetRef.current };
        if (calibrationSaveTimerRef.current !== null) clearTimeout(calibrationSaveTimerRef.current);
        calibrationSaveTimerRef.current = setTimeout(() => {
          flushPendingCalibration();
        }, 350);
      }
    },
    [flushPendingCalibration],
  );

  useEffect(() => subscribeFillSettingsUpdated((incomingLocal) => {
    if (writingLocalFillRef.current) return;
    const changes = diffFillSettingsPatch(lastSyncedLocalFillRef.current, incomingLocal);
    lastSyncedLocalFillRef.current = incomingLocal;
    for (const key of materialAppliedRef.current) {
      delete changes[key];
    }
    if (isMachineProfilesHydrated()) {
      delete changes.accelerationMmS2;
      delete changes.scanOffsetMm;
      delete changes.scanOffsetTable;
    }
    if (Object.keys(changes).length === 0) return;
    setFillSettings((prev) => normalizeFillSettings({ ...prev, ...changes }));
  }), [setFillSettings]);

  const [machineMotionStore, setMachineMotionStore] = useState(() => readMachineMotionStore());
  useEffect(() => {
    const onMotion = (e) => {
      if (e?.detail) setMachineMotionStore(e.detail);
    };
    window.addEventListener(MACHINE_MOTION_EVENT, onMotion);
    return () => window.removeEventListener(MACHINE_MOTION_EVENT, onMotion);
  }, []);
  const machineMotion = resolveMachineMotionForTarget(machineMotionStore, target);

  const [workspaceLimitsStore, setWorkspaceLimitsStore] = useState(() => readWorkspaceLimitsStore());
  const [canEditProfiles, setCanEditProfiles] = useState(() => canEditMachineProfiles());
  useEffect(() => {
    const onLimits = (e) => {
      if (e?.detail) setWorkspaceLimitsStore(e.detail);
      setCanEditProfiles(canEditMachineProfiles());
    };
    const onProfile = (e) => {
      setWorkspaceLimitsStore(readWorkspaceLimitsStore());
      setCanEditProfiles(canEditMachineProfiles());
      if (calibrationSaveTimerRef.current !== null) return;
      const profiles = e?.detail || getRuntimeMachineState().profiles;
      setFillSettings((prev) => applyMachineCalibrationToFillSettings(prev, profiles, targetRef.current));
    };
    window.addEventListener(WORKSPACE_LIMITS_EVENT, onLimits);
    window.addEventListener(MACHINE_PROFILE_EVENT, onProfile);
    return () => {
      window.removeEventListener(WORKSPACE_LIMITS_EVENT, onLimits);
      window.removeEventListener(MACHINE_PROFILE_EVENT, onProfile);
    };
  }, [setFillSettings]);

  const targetKey = connectionTargetKey(target);
  const prevTargetKeyRef = useRef(targetKey);
  useEffect(() => {
    if (prevTargetKeyRef.current !== targetKey) {
      prevTargetKeyRef.current = targetKey;
      flushPendingCalibration();
      if (isMachineProfilesHydrated()) {
        setFillSettings((prev) =>
          applyMachineCalibrationToFillSettings(prev, getRuntimeMachineState().profiles, targetRef.current),
        );
      }
    }
  }, [targetKey, flushPendingCalibration, setFillSettings]);

  useEffect(() => () => flushPendingCalibration(), [flushPendingCalibration]);

  const effectiveWorkspaceLimits = resolveWorkspaceLimitsForTarget(workspaceLimitsStore, target);
  const maxWidthMm = effectiveWorkspaceLimits.x_travel_mm;
  const maxHeightMm = effectiveWorkspaceLimits.y_travel_mm;
  const motionPayload = machineMotionPayload(fillSettings, machineMotion);

  const resetManualLimits = useCallback(async () => {
    if (!canEditMachineProfiles()) return;
    const res = await resetManualWorkspaceLimits(targetRef.current);
    setWorkspaceLimitsStore(readWorkspaceLimitsStore());
    if (!res.ok && !res.skipped) {
      void showAlert(res.error || "恢复固件行程失败", { title: "未恢复行程", tone: "warning" });
    }
  }, []);

  const [framingShape, setFramingShape] = useState(() => readFramingShape());
  useEffect(() => {
    const onShape = (e) => {
      const next = e?.detail?.shape;
      if (next === "hull" || next === "box") setFramingShape(next);
    };
    window.addEventListener(FRAMING_SHAPE_EVENT, onShape);
    return () => window.removeEventListener(FRAMING_SHAPE_EVENT, onShape);
  }, []);

  const handleFramingShapeChange = useCallback((next) => {
    const shape = next === "hull" ? "hull" : "box";
    setFramingShape(shape);
    if (!canEditMachineProfiles()) return;
    void saveFramingShapeSetting(shape).then((res) => {
      if (!res.ok) {
        setFramingShape(res.shape || "box");
        void showAlert(res.error || "保存走边框方式失败", { title: "走边框方式未保存", tone: "warning" });
      }
    });
  }, []);

  const applyRecommendationLayer = useCallback((rec) => {
    const layer = materialLayerFromRecommendation(rec);
    setMaterialLayer(layer);
    if (layer && layer.key !== materialLayerKeyRef.current) {
      materialLayerKeyRef.current = layer.key;
      lastSyncedLocalFillRef.current = readFillSettings();
      const next = applyMaterialLayer(
        readFillSettingsWithMachineCalibration(readFillSettings, targetRef.current),
        layer,
      );
      setFillSettings(next.settings);
      setMaterialApplied(next.applied);
    }
  }, [setFillSettings, setMaterialApplied]);

  const clearRecommendationLayer = useCallback(() => {
    setMaterialLayer(null);
    if (materialLayerKeyRef.current) {
      materialLayerKeyRef.current = "";
      lastSyncedLocalFillRef.current = readFillSettings();
      setFillSettings(readFillSettingsWithMachineCalibration(readFillSettings, targetRef.current));
      setMaterialApplied([]);
    }
  }, [setFillSettings, setMaterialApplied]);

  const saveLayerOptionsToMaterial = useCallback(
    async ({ withFill, withCut = false, errorTitle = "设置不对", onMissing = null, onSaved = null }) => {
      if (!materialLayer) {
        onMissing?.();
        return false;
      }
      const kindLabel = withCut ? "切割" : "填充";
      const payload = materialLayerPayload(fillSettings, { withFill, withCut });
      if (payload.error) {
        void showAlert(payload.error, { title: errorTitle, tone: "warning" });
        return false;
      }
      const ok = await showConfirm(
        `把当前${kindLabel}设置存进材料库「${materialLayer.label}」？\n以后选这个材料会自动带出；双向扫描偏移与机器加速度跟机器走，不随材料保存。`,
        { title: "保存到材料库", confirmText: "保存到材料库", cancelText: "取消" },
      );
      if (!ok) return false;
      const res = await postJson("/api/material-lab/manage", materialLayerSaveRequest(materialLayer, payload));
      if (res.ok && res.data?.success) {
        notifyMaterialsUpdated();
        materialLayerKeyRef.current = "";
        onSaved?.(`已把${kindLabel}设置存进材料库「${materialLayer.label}」`);
        return true;
      }
      void showAlert(res.data?.result || res.error || "保存失败", { title: "保存到材料库失败", tone: "error" });
      return false;
    },
    [fillSettings, materialLayer],
  );

  return {
    fillSettings,
    setFillSettings,
    updateFillSettings,
    flushPendingCalibration,
    materialLayer,
    materialApplied,
    applyRecommendationLayer,
    clearRecommendationLayer,
    saveLayerOptionsToMaterial,
    effectiveWorkspaceLimits,
    maxWidthMm,
    maxHeightMm,
    canEditProfiles,
    resetManualLimits,
    motionPayload,
    framingShape,
    handleFramingShapeChange,
  };
}
