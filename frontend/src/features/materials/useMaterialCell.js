import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { postJson } from "../../api/client.js";
import { showConfirm } from "../../ui/appDialog.js";
import {
  buildMachineMaterialClearPayload,
  buildMachineMaterialSetPayload,
  findMachineMaterialEntry,
  machineMaterialModeLabel,
} from "../../shared/materials/machineMaterials.js";
import {
  isCellEditorDirty,
  isSurfaceKey,
  powerScaleToPercent,
  recentWorkflowToEditorState,
  resolveCellEditorValues,
  thicknessChipLabel,
} from "./materialLabState.js";
import { notifyMaterialsUpdated } from "../../shared/materials/materialSelectState.js";

/**
 * 单条材料参数的编辑、保存、清除机器实测、删除当前厚度与套用最近工作流 hook（material.md §3.4）。
 * - 通用库条目含 `travel_rate`、`threshold`、`laser_min_power`、`title`、`notes`、`aliases`，
 *   保存通用库时原样带回，绝不用默认值覆写；
 * - 连着已登记机器时支持两种保存方式：
 *   1) 新弹层传入显式 `saveTo("machine" | "library")`（保存前必须由用户自己选，不预选）；
 *   2) 旧页面传入 `askSaveTarget` 回调弹窗询问。
 */
export function useMaterialCell({
  materials = {},
  materialName = "",
  thicknessKey = "",
  mode = "raster",
  registeredMachine = null,
  currentTarget = "",
  readOnly = false,
  libraryReady = true,
  refreshMachines = null,
  setMachinesStatus = null,
  reloadLibrary = null,
  askSaveTarget = null,
  onAppliedRecent = null,
  autoSyncOnSelectionChange = false,
} = {}) {
  const [minPower, setMinPower] = useState(0);
  const [maxPower, setMaxPower] = useState(420);
  const [feedRate, setFeedRate] = useState(1800);
  const [travelRate, setTravelRate] = useState(3000);
  const [passes, setPasses] = useState(1);
  const [pixelSize, setPixelSize] = useState(0.1);
  const [threshold, setThreshold] = useState(-1);
  const [midtoneGamma, setMidtoneGamma] = useState(1);
  const [notes, setNotes] = useState("");
  const [entryTitle, setEntryTitle] = useState("");
  const [aliases, setAliases] = useState("");
  const [hasSavedCell, setHasSavedCell] = useState(true);
  const [status, setStatus] = useState("");
  const [clearingMode, setClearingMode] = useState("");
  const [saving, setSaving] = useState(false);

  const mountedRef = useRef(true);
  const statusTimerRef = useRef(null);
  const refreshMachinesRef = useRef(refreshMachines);
  const setMachinesStatusRef = useRef(setMachinesStatus);
  const reloadLibraryRef = useRef(reloadLibrary);
  const askSaveTargetRef = useRef(askSaveTarget);
  const onAppliedRecentRef = useRef(onAppliedRecent);
  refreshMachinesRef.current = refreshMachines;
  setMachinesStatusRef.current = setMachinesStatus;
  reloadLibraryRef.current = reloadLibrary;
  askSaveTargetRef.current = askSaveTarget;
  onAppliedRecentRef.current = onAppliedRecent;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (statusTimerRef.current) {
        clearTimeout(statusTimerRef.current);
        statusTimerRef.current = null;
      }
    };
  }, []);

  const flashStatus = useCallback((message, clearAfterMs = 0) => {
    if (statusTimerRef.current) {
      clearTimeout(statusTimerRef.current);
      statusTimerRef.current = null;
    }
    setStatus(message);
    if (clearAfterMs > 0) {
      statusTimerRef.current = setTimeout(() => {
        statusTimerRef.current = null;
        if (mountedRef.current) setStatus("");
      }, clearAfterMs);
    }
  }, []);

  const applyFromLibrary = useCallback(
    (allMats, matName, thickKey, targetMode, { preferMachine = false, machine = null } = {}) => {
      const libMode = targetMode === "photo" ? "raster" : targetMode;
      const resolved = resolveCellEditorValues(allMats, matName, thickKey, libMode);
      const matAliases = allMats?.[matName]?.aliases;
      const machineHit = preferMachine && machine
        ? (
          findMachineMaterialEntry(machine, matName, matAliases, thickKey, targetMode)
          || (targetMode === "photo"
            ? findMachineMaterialEntry(machine, matName, matAliases, thickKey, "raster")
            : null)
        )
        : null;
      const machineEntry = machineHit?.entry || null;

      setMinPower(resolved.minPower);
      setMaxPower(machineEntry?.laser_max_power ?? resolved.maxPower);
      setFeedRate(machineEntry?.feed_rate ?? resolved.feedRate);
      setTravelRate(resolved.travelRate);
      setPasses(machineEntry?.passes ?? resolved.passes);
      setPixelSize(machineEntry?.line_interval_mm ?? resolved.pixelSize);
      setThreshold(resolved.threshold);
      const gamma = Number(machineEntry?.midtone_gamma);
      setMidtoneGamma(Number.isFinite(gamma) && gamma >= 0.4 && gamma <= 2.5 ? gamma : 1);
      setNotes(resolved.notes);
      setEntryTitle(resolved.title || "");
      setAliases(resolved.aliases);
      setHasSavedCell(Boolean(machineEntry || resolved.hasSavedCell));
    },
    [],
  );

  useEffect(() => {
    if (!autoSyncOnSelectionChange || !materialName) return;
    applyFromLibrary(materials, materialName, thicknessKey, mode, {
      preferMachine: true,
      machine: registeredMachine,
    });
  }, [autoSyncOnSelectionChange, materials, materialName, thicknessKey, mode, registeredMachine, applyFromLibrary]);

  const dirty = useMemo(
    () =>
      isCellEditorDirty(materials, materialName, thicknessKey, mode === "photo" ? "raster" : mode, {
        maxPower,
        feedRate,
        passes,
        pixelSize,
        aliases,
        entryTitle,
        notes,
      }),
    [materials, materialName, thicknessKey, mode, maxPower, feedRate, passes, pixelSize, aliases, entryTitle, notes],
  );

  const reset = useCallback(
    ({ preferMachine = false } = {}) => {
      applyFromLibrary(materials, materialName, thicknessKey, mode, {
        preferMachine,
        machine: registeredMachine,
      });
    },
    [applyFromLibrary, materials, materialName, thicknessKey, mode, registeredMachine],
  );

  const validateDraft = useCallback(
    ({ surface, targetMode, allowExtendedPasses = false } = {}) => {
      const trimmedMat = String(materialName || "").trim();
      const thickNum = Number(thicknessKey);
      if (!trimmedMat) return { error: "请先新建或选择材料" };
      if (surface && targetMode === "cut") {
        return { error: "表面通用条目只存雕刻参数，切割请按真实厚度保存" };
      }
      if (!surface && (!Number.isFinite(thickNum) || thickNum <= 0)) {
        return { error: "厚度必须大于 0" };
      }
      const maxP = Number(maxPower);
      if (!Number.isFinite(maxP) || maxP < 0 || maxP > 1000) {
        return { error: "最大激光功率须在 0 ~ 100% 之间" };
      }
      const feedNum = Number(feedRate);
      if (!Number.isFinite(feedNum) || feedNum < 1) {
        return { error: "加工进给速度须至少为 1 mm/min" };
      }
      const passesNum = Number(passes);
      const maxPasses = allowExtendedPasses ? 100 : 5;
      if (!Number.isInteger(passesNum) || passesNum < 1 || passesNum > maxPasses) {
        return { error: `加工遍数须为 1 ~ ${maxPasses} 的整数` };
      }
      const pixNum = Number(pixelSize);
      if ((targetMode === "raster" || targetMode === "photo") && (!Number.isFinite(pixNum) || pixNum <= 0)) {
        return { error: "线距 / 点距须大于 0 mm" };
      }
      const safeMinP = Number.isFinite(Number(minPower))
        ? Math.max(0, Math.min(Math.round(Number(minPower)), Math.round(maxP)))
        : 0;
      const gammaNum = Number(midtoneGamma);
      if (targetMode === "photo" && (!Number.isFinite(gammaNum) || gammaNum < 0.4 || gammaNum > 2.5)) {
        return { error: "照片中间调须在 0.40 ~ 2.50 之间" };
      }
      return {
        trimmedMat,
        thickNum,
        maxP,
        feedNum,
        passesNum,
        pixNum,
        safeMinP,
        gammaNum,
      };
    },
    [materialName, thicknessKey, maxPower, feedRate, passes, pixelSize, minPower, midtoneGamma],
  );

  /**
   * 显式保存到 `"machine"`（只给这台机器）或 `"library"`（所有机器都用）。
   */
  const saveTo = useCallback(
    async (targetChoice, { toSurface = false } = {}) => {
      if (readOnly || !libraryReady) {
        flashStatus("保存失败: 当前不可写入材料库");
        return { ok: false, error: "当前不可写入材料库" };
      }
      const surface = toSurface === true || isSurfaceKey(thicknessKey);
      const targetMode = mode === "photo" ? "photo" : mode === "cut" ? "cut" : mode === "outline" ? "outline" : "raster";
      const validated = validateDraft({ surface, targetMode, allowExtendedPasses: false });
      if (validated.error) {
        flashStatus(`保存失败: ${validated.error}`);
        return { ok: false, error: validated.error };
      }

      if (targetChoice === "machine") {
        if (!registeredMachine || !currentTarget) {
          const msg = "未连接已登记的机器，无法只保存到这台机器";
          flashStatus(`保存失败: ${msg}`);
          return { ok: false, error: msg };
        }
        const machineLabel = registeredMachine.display_name || currentTarget;
        const built = buildMachineMaterialSetPayload({
          target: currentTarget,
          material: validated.trimmedMat,
          thickness: surface ? "surface" : String(validated.thickNum),
          mode: targetMode,
          laserMaxPower: Math.round(validated.maxP),
          feedRate: validated.feedNum,
          passes: validated.passesNum,
          lineIntervalMm: (targetMode === "raster" || targetMode === "photo") && Number.isFinite(validated.pixNum) && validated.pixNum > 0
            ? validated.pixNum
            : null,
          midtoneGamma: targetMode === "photo" ? validated.gammaNum : null,
          source: "manual",
        });
        if (built.error) {
          flashStatus(`保存失败: ${built.error}`);
          return { ok: false, error: built.error };
        }
        setSaving(true);
        flashStatus("正在保存到这台机器...");
        try {
          const res = await postJson("/api/machines", built.payload);
          if (res.ok && res.data?.success) {
            if (Array.isArray(res.data.result?.machines)) {
              setMachinesStatusRef.current?.({ machines: res.data.result.machines });
            } else {
              await refreshMachinesRef.current?.();
            }
            notifyMaterialsUpdated();
            flashStatus(`已保存到这台机器（${machineLabel}）！`, 3000);
            return { ok: true, target: "machine" };
          }
          const msg = res.data?.result || "未知错误";
          flashStatus(`保存失败: ${msg}`);
          return { ok: false, error: msg };
        } catch (e) {
          const msg = e instanceof Error ? e.message : String(e);
          flashStatus(`保存异常: ${msg}`);
          return { ok: false, error: msg };
        } finally {
          if (mountedRef.current) setSaving(false);
        }
      }

      if (targetMode === "photo") {
        const msg = "通用材料库没有单独的照片参数槽位，照片参数只能存给这台机器";
        flashStatus(`保存失败: ${msg}`);
        return { ok: false, error: msg };
      }

      setSaving(true);
      flashStatus("正在保存...");
      const payload = {
        action: "save",
        material: validated.trimmedMat,
        ...(surface ? { surface: true } : { thickness_mm: validated.thickNum }),
        title: String(entryTitle ?? "").trim(),
        laser_mode: targetMode === "cut" ? "cut" : "engrave",
        engraving_mode: targetMode === "cut" ? "" : targetMode,
        laser_min_power: validated.safeMinP,
        laser_max_power: Math.round(validated.maxP),
        feed_rate: validated.feedNum,
        travel_rate: Number(travelRate),
        passes: validated.passesNum,
        pixel_size_mm: Number.isFinite(validated.pixNum) && validated.pixNum > 0 ? validated.pixNum : 0.1,
        threshold: Number(threshold),
        notes: String(notes ?? "").trim(),
        aliases: String(aliases ?? "").split(/[,，\s]+/).map((s) => s.trim()).filter(Boolean),
      };

      try {
        const res = await postJson("/api/material-lab/manage", payload);
        if (res.ok && res.data?.success) {
          flashStatus(surface ? "参数已成功保存为表面通用条目！" : "参数已成功保存！", 3000);
          notifyMaterialsUpdated();
          await reloadLibraryRef.current?.({
            material: validated.trimmedMat,
            thickness: surface ? "surface" : String(validated.thickNum),
            mode: targetMode,
          });
          return { ok: true, target: "library" };
        }
        const msg = res.data?.result || "未知错误";
        flashStatus(`保存失败: ${msg}`);
        return { ok: false, error: msg };
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        flashStatus(`保存异常: ${msg}`);
        return { ok: false, error: msg };
      } finally {
        if (mountedRef.current) setSaving(false);
      }
    },
    [
      readOnly,
      libraryReady,
      thicknessKey,
      mode,
      validateDraft,
      registeredMachine,
      currentTarget,
      entryTitle,
      travelRate,
      threshold,
      notes,
      aliases,
      flashStatus,
    ],
  );

  /**
   * 兼容旧页保存入口：连着已登记机器时通过 `askSaveTarget` 询问（默认不预选），再委托 `saveTo`。
   */
  const saveParams = useCallback(
    async (toSurface = false) => {
      const surface = toSurface === true || isSurfaceKey(thicknessKey);
      const targetMode = mode === "photo" ? "photo" : mode === "cut" ? "cut" : mode === "outline" ? "outline" : "raster";
      const validated = validateDraft({ surface, targetMode, allowExtendedPasses: false });
      if (validated.error) {
        flashStatus(`保存失败: ${validated.error}`);
        return { ok: false, error: validated.error };
      }

      if (registeredMachine && currentTarget && askSaveTargetRef.current) {
        const machineLabel = registeredMachine.display_name || currentTarget;
        const thickLabel = surface ? "表面通用" : `${validated.thickNum} mm`;
        const modeLabel = machineMaterialModeLabel(targetMode);
        const saveTarget = await askSaveTargetRef.current({
          title: "选择要修改哪一份参数",
          subtitle: `「${validated.trimmedMat} · ${thickLabel} · ${modeLabel}」：功率 ${powerScaleToPercent(validated.maxP)}% · 速度 ${Math.round(validated.feedNum)} mm/min · ${validated.passesNum} 遍`,
          defaultChoice: "",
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
        if (!saveTarget) return { ok: false, cancelled: true };
        return saveTo(saveTarget, { toSurface });
      }
      return saveTo("library", { toSurface });
    },
    [thicknessKey, mode, validateDraft, registeredMachine, currentTarget, flashStatus, saveTo],
  );

  /**
   * 清除当前机器某用途的实测材料参数，回到通用推荐（r111）。
   */
  const clearMachine = useCallback(
    async (targetMode = mode) => {
      if (readOnly || clearingMode || !registeredMachine || !currentTarget || !materialName || !thicknessKey) {
        return { ok: false, cancelled: true };
      }
      const modeLabel = machineMaterialModeLabel(targetMode);
      const thickLabel = thicknessChipLabel(thicknessKey);
      const machineLabel = registeredMachine.display_name || currentTarget;
      const confirmed = await showConfirm(
        `确定清除「${materialName} · ${thickLabel} · ${modeLabel}」在这台机器（${machineLabel}）上的实测值吗？\n\n清除后回到通用推荐。`,
        {
          title: "清除实测值",
          tone: "warning",
          danger: true,
          confirmText: "清除实测值",
          cancelText: "取消",
        },
      );
      if (!confirmed) return { ok: false, cancelled: true };

      const built = buildMachineMaterialClearPayload({
        target: currentTarget,
        material: materialName,
        thickness: thicknessKey,
        mode: targetMode,
      });
      if (built.error) {
        flashStatus(`清除失败: ${built.error}`);
        return { ok: false, error: built.error };
      }

      setClearingMode(targetMode);
      flashStatus("正在清除实测值...");
      try {
        const res = await postJson("/api/machines", built.payload);
        if (res.ok && res.data?.success) {
          if (Array.isArray(res.data.result?.machines)) {
            setMachinesStatusRef.current?.({ machines: res.data.result.machines });
          } else {
            await refreshMachinesRef.current?.();
          }
          notifyMaterialsUpdated();
          flashStatus("已清除实测值，已回到通用推荐", 3000);
          return { ok: true };
        }
        const msg = res.data?.result || "未知错误";
        flashStatus(`清除失败: ${msg}`);
        return { ok: false, error: msg };
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        flashStatus(`清除异常: ${msg}`);
        return { ok: false, error: msg };
      } finally {
        if (mountedRef.current) setClearingMode("");
      }
    },
    [mode, readOnly, clearingMode, registeredMachine, currentTarget, materialName, thicknessKey, flashStatus],
  );

  /**
   * 仅删除当前厚度（多厚度材料用，删除前二次确认）。
   */
  const deleteCurrentThickness = useCallback(async () => {
    if (!materialName || !thicknessKey || readOnly || !libraryReady) {
      return { ok: false, cancelled: true };
    }
    const surface = isSurfaceKey(thicknessKey);
    const thicknessLabel = thicknessChipLabel(thicknessKey);
    const confirmed = await showConfirm(
      `确定删除「${materialName}」的 ${thicknessLabel} ${surface ? "条目" : "厚度规格"}及其下的全部参数吗？`,
      {
        title: "删除当前厚度",
        tone: "warning",
        danger: true,
        confirmText: "删除厚度",
      },
    );
    if (!confirmed) return { ok: false, cancelled: true };

    flashStatus("正在删除厚度...");
    try {
      const res = await postJson("/api/material-lab/manage", {
        action: "delete",
        material: materialName,
        ...(surface ? { surface: true } : { thickness_mm: Number(thicknessKey) }),
        confirmed: true,
      });
      if (res.ok && res.data?.success) {
        flashStatus(`已移除 ${thicknessLabel}`, 3000);
        notifyMaterialsUpdated();
        await reloadLibraryRef.current?.({ material: materialName, mode });
        return { ok: true };
      }
      const msg = res.data?.result || "未知错误";
      flashStatus(`删除失败: ${msg}`);
      return { ok: false, error: msg };
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      flashStatus(`删除异常: ${msg}`);
      return { ok: false, error: msg };
    }
  }, [materialName, thicknessKey, mode, readOnly, libraryReady, flashStatus]);

  /**
   * 拉取最近一次工作流的真实加工参数到编辑器草稿（清空 entryTitle / notes，避免覆盖目标条目备注）。
   */
  const applyRecent = useCallback(async () => {
    flashStatus("正在拉取最近加工参数...");
    try {
      const res = await postJson("/api/material-lab/recent", {});
      if (res.ok && res.data?.success) {
        const next = recentWorkflowToEditorState(res.data.result, {
          materials,
          fallbackMaterial: materialName,
          fallbackThickness: thicknessKey,
        });
        onAppliedRecentRef.current?.(next);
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
        flashStatus("已提取最近工作流真实参数（点下方保存即可入库）", 4000);
        return { ok: true, next };
      }
      const msg = res.data?.result || "最近无可用参数";
      flashStatus(msg);
      return { ok: false, error: msg };
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      flashStatus(`套用异常: ${msg}`);
      return { ok: false, error: msg };
    }
  }, [materials, materialName, thicknessKey, flashStatus]);

  return {
    minPower,
    setMinPower,
    maxPower,
    setMaxPower,
    feedRate,
    setFeedRate,
    travelRate,
    setTravelRate,
    passes,
    setPasses,
    pixelSize,
    setPixelSize,
    threshold,
    setThreshold,
    midtoneGamma,
    setMidtoneGamma,
    notes,
    setNotes,
    entryTitle,
    setEntryTitle,
    aliases,
    setAliases,
    hasSavedCell,
    setHasSavedCell,
    dirty,
    status,
    flashStatus,
    clearingMode,
    saving,
    applyFromLibrary,
    reset,
    saveTo,
    saveParams,
    clearMachine,
    deleteCurrentThickness,
    applyRecent,
  };
}
