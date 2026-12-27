import { useCallback, useEffect, useRef, useState } from "react";
import { apiFetch, getJson } from "../../api/client.js";
import { backendTargetMatchesLocal, connectionTargetKey } from "../../shared/device/deviceConnection.js";
import { drawRecommendEngravingMode, effectiveDrawVectorStyle } from "../../shared/engrave/drawConnection.js";
import { composeLayeredMaterialRecommendation } from "../../features/draw/drawLayers.js";
import { linkCheckTarget } from "../../shared/device/linkCheck.js";
import {
  applyMaterialLibraryRefresh,
  applyMaterialSelectChange,
  CUSTOM_OPTION_VALUE,
  findMaterialOption,
  loadUiMaterialOptions,
  restoreMaterialSelectState,
  returnToLibrary,
  subscribeMaterialsUpdated,
} from "../../shared/materials/materialSelectState.js";

/**
 * 创作画板的材料库选项加载、窗口聚焦/跨页联动刷新、推荐功率速度查询与自填/库选切换。
 */
export function useDrawMaterials({
  form,
  formRef,
  setForm,
  dirtyFormKeysRef,
  drawMode,
  hasSceneImages,
  vectorRasterFallback,
  applyRecommendationLayer,
  clearRecommendationLayer,
  layersActive = false,
  hasAssignedLayers = false,
  layersCounts = null,
  engraveLayerStyle = "outline",
  connectionStatus = null,
}) {
  const [materialLibrary, setMaterialLibrary] = useState([]);
  const [materialMode, setMaterialMode] = useState("custom");
  const matchedLibraryMaterial = materialMode === "library"
    ? findMaterialOption(materialLibrary, form.material)
    : null;
  const isSurfaceOnlyLibMat = Boolean(
    matchedLibraryMaterial && (matchedLibraryMaterial.thicknesses || []).length === 0 && matchedLibraryMaterial.surface,
  );
  const effectiveVectorStyle = effectiveDrawVectorStyle(form.vector_style, {
    hasSceneImages,
    surfaceOnly: isSurfaceOnlyLibMat,
  });
  const [materialSelectValue, setMaterialSelectValue] = useState(CUSTOM_OPTION_VALUE);
  const [materialRefreshBusy, setMaterialRefreshBusy] = useState(false);
  const [recPowerPct, setRecPowerPct] = useState(40);
  const [recFeedMpm, setRecFeedMpm] = useState(1500);
  const [recPasses, setRecPasses] = useState(1);
  const [recPixelSizeMm, setRecPixelSizeMm] = useState(null);
  const [hasRec, setHasRec] = useState(true);
  const [recParamSource, setRecParamSource] = useState(null);
  const [singleRec, setSingleRec] = useState(null);
  const [layerRecs, setLayerRecs] = useState({
    image: { powerPct: null, feedMpm: null, passes: null, pixelSizeMm: null, hasRec: false, rawRec: null },
    engrave: { powerPct: null, feedMpm: null, passes: null, pixelSizeMm: null, hasRec: false, rawRec: null },
    cut: { powerPct: null, feedMpm: null, passes: null, pixelSizeMm: null, hasRec: false, rawRec: null },
  });
  const [recRefreshTick, setRecRefreshTick] = useState(0);
  const currentTarget = linkCheckTarget(form);
  const currentTargetKey = connectionTargetKey(form);
  const isCurrentTargetConnected = Boolean(
    connectionStatus?.connected
    && Boolean(currentTarget)
    && (
      !connectionStatus.targetKey
      || (Boolean(currentTargetKey) && backendTargetMatchesLocal(connectionStatus.targetKey, currentTargetKey))
    ),
  );

  const materialLibraryRef = useRef(materialLibrary);
  const materialModeRef = useRef(materialMode);
  const materialLoadedOnceRef = useRef(false);
  const materialRefreshGenerationRef = useRef(0);
  materialLibraryRef.current = materialLibrary;
  materialModeRef.current = materialMode;

  const applyHydratedMaterialForm = useCallback((mergedMat, mergedThick) => {
    if (!Array.isArray(materialLibraryRef.current) || materialLibraryRef.current.length === 0) return;
    const restoredMat = restoreMaterialSelectState({
      materials: materialLibraryRef.current,
      savedMaterial: mergedMat,
      savedThickness: mergedThick,
    });
    setMaterialLibrary(restoredMat.materials);
    setMaterialMode(restoredMat.mode);
    setMaterialSelectValue(restoredMat.selectValue);
  }, []);

  const refreshMaterialLibrary = useCallback(async () => {
    const generation = ++materialRefreshGenerationRef.current;
    setMaterialRefreshBusy(true);
    try {
      const currentForm = formRef.current;
      const loaded = await loadUiMaterialOptions(apiFetch);
      if (generation !== materialRefreshGenerationRef.current) return;
      const decision = applyMaterialLibraryRefresh({
        loaded,
        currentMode: materialModeRef.current,
        currentMaterial: currentForm.material,
        currentThickness: currentForm.thickness_mm,
        previousMaterials: materialLibraryRef.current,
        hasLoadedOnce: materialLoadedOnceRef.current,
      });
      if (!decision.applied) return;
      if (loaded.ok) materialLoadedOnceRef.current = true;
      setMaterialLibrary(decision.materials);
      setMaterialMode(decision.mode);
      setMaterialSelectValue(decision.selectValue);
      setForm((current) => ({
        ...current,
        material: decision.material || currentForm.material,
        thickness_mm: decision.thickness_mm || currentForm.thickness_mm,
      }));
      setRecRefreshTick((n) => n + 1);
    } finally {
      if (generation === materialRefreshGenerationRef.current) {
        setMaterialRefreshBusy(false);
      }
    }
  }, [formRef, setForm]);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      const generation = ++materialRefreshGenerationRef.current;
      const loaded = await loadUiMaterialOptions(apiFetch);
      if (cancelled || generation !== materialRefreshGenerationRef.current) return;
      const currentForm = formRef.current;
      const restored = restoreMaterialSelectState({
        materials: loaded.materials,
        savedMaterial: currentForm.material,
        savedThickness: currentForm.thickness_mm,
      });
      if (loaded.ok) materialLoadedOnceRef.current = true;
      setMaterialLibrary(restored.materials);
      setMaterialMode(restored.mode);
      setMaterialSelectValue(restored.selectValue);
      setForm((current) => ({
        ...current,
        material: restored.material || currentForm.material,
        thickness_mm: restored.thickness_mm || currentForm.thickness_mm,
      }));
    })();
    return () => {
      cancelled = true;
    };
  }, [formRef, setForm]);

  useEffect(() => {
    const onFocus = () => {
      void refreshMaterialLibrary();
    };
    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        void refreshMaterialLibrary();
      }
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);
    const unsubscribeMaterials = subscribeMaterialsUpdated(refreshMaterialLibrary);
    return () => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
      unsubscribeMaterials();
    };
  }, [refreshMaterialLibrary]);

  useEffect(() => {
    let cancelled = false;
    const mat = String(form.material || "").trim();
    const thick = String(form.thickness_mm || "").trim();
    if (!mat || !thick || !(Number(thick) > 0)) {
      setHasRec(false);
      setRecParamSource(null);
      setRecPixelSizeMm(null);
      setSingleRec(null);
      return undefined;
    }
    const recMode = vectorRasterFallback ? "raster" : drawRecommendEngravingMode(drawMode, effectiveVectorStyle);
    const query = new URLSearchParams(
      recMode === "cut"
        ? { material: mat, thickness_mm: thick, laser_mode: "cut" }
        : { material: mat, thickness_mm: thick, laser_mode: "engrave", engraving_mode: recMode },
    );
    if (recMode === "raster" && (drawMode === "raster" || vectorRasterFallback)) {
      query.set("purpose", "photo");
    }
    if (isCurrentTargetConnected && currentTarget) {
      query.set("target", currentTarget);
    }
    getJson(`/api/ui/material-recommendation?${query.toString()}`).then((res) => {
      if (cancelled) return;
      if (!res.ok || !res.data?.success || !res.data.result) {
        setHasRec(false);
        setRecParamSource(null);
        setRecPixelSizeMm(null);
        setSingleRec(null);
        return;
      }
      const rec = res.data.result;
      if (rec.laser_max_power != null) setRecPowerPct(Math.round(rec.laser_max_power / 10));
      if (rec.feed_rate != null) setRecFeedMpm(Math.round(rec.feed_rate));
      setRecPasses(Math.max(1, Math.round(rec.passes || 1)));
      const px = Number(rec.pixel_size_mm);
      setRecPixelSizeMm(rec.pixel_size_mm != null && Number.isFinite(px) && px > 0 ? px : null);
      setRecParamSource(
        isCurrentTargetConnected && rec.param_source && typeof rec.param_source === "object"
          ? rec.param_source
          : null,
      );
      setHasRec(true);
      setSingleRec(rec);
    });
    return () => {
      cancelled = true;
    };
  }, [
    form.material,
    form.thickness_mm,
    drawMode,
    effectiveVectorStyle,
    vectorRasterFallback,
    currentTarget,
    isCurrentTargetConnected,
    connectionStatus?.connected,
    connectionStatus?.targetKey,
    recRefreshTick,
  ]);

  useEffect(() => {
    if (!layersActive) return undefined;
    let cancelled = false;
    const mat = String(form.material || "").trim();
    const thick = String(form.thickness_mm || "").trim();
    const emptyLayerRec = () => ({
      powerPct: null,
      feedMpm: null,
      passes: null,
      pixelSizeMm: null,
      hasRec: false,
      fill_options: null,
      cut_options: null,
      rawRec: null,
    });
    if (!mat || !thick || !(Number(thick) > 0)) {
      setLayerRecs({
        image: emptyLayerRec(),
        engrave: emptyLayerRec(),
        cut: emptyLayerRec(),
      });
      return undefined;
    }
    const engraveMode = engraveLayerStyle === "fill" ? "raster" : "outline";
    const fetchRec = async (params) => {
      try {
        const search = new URLSearchParams(params);
        if (isCurrentTargetConnected && currentTarget) search.set("target", currentTarget);
        const res = await getJson(`/api/ui/material-recommendation?${search.toString()}`);
        if (res.ok && res.data?.success && res.data.result) {
          const rec = res.data.result;
          const powerPct = rec.laser_max_power != null ? Math.round(rec.laser_max_power / 10) : null;
          const feedMpm = rec.feed_rate != null ? Math.round(rec.feed_rate) : null;
          const px = Number(rec.pixel_size_mm);
          if (powerPct != null && powerPct > 0 && feedMpm != null && feedMpm > 0) {
            return {
              powerPct,
              feedMpm,
              passes: Math.max(1, Math.round(rec.passes || 1)),
              pixelSizeMm: rec.pixel_size_mm != null && Number.isFinite(px) && px > 0 ? px : null,
              hasRec: true,
              fill_options: rec.fill_options ?? null,
              cut_options: rec.cut_options ?? null,
              rawRec: rec,
            };
          }
        }
      } catch {
        // 推荐查询失败时不捏造兜底数值，交由界面明确提示“没有推荐参数”
      }
      return emptyLayerRec();
    };
    Promise.all([
      fetchRec({ material: mat, thickness_mm: thick, laser_mode: "engrave", engraving_mode: "raster", purpose: "photo" }),
      fetchRec({ material: mat, thickness_mm: thick, laser_mode: "engrave", engraving_mode: engraveMode }),
      isSurfaceOnlyLibMat
        ? Promise.resolve(emptyLayerRec())
        : fetchRec({ material: mat, thickness_mm: thick, laser_mode: "cut" }),
    ]).then(([imageRec, engraveRec, cutRec]) => {
      if (cancelled) return;
      setLayerRecs({ image: imageRec, engrave: engraveRec, cut: cutRec });
    });
    return () => {
      cancelled = true;
    };
  }, [layersActive, form.material, form.thickness_mm, engraveLayerStyle, isSurfaceOnlyLibMat, currentTarget, isCurrentTargetConnected, connectionStatus?.connected, connectionStatus?.targetKey, recRefreshTick]);

  // 只依赖三个计数值，避免父组件每次重建 layersCounts 对象时重复套用推荐
  const imageLayerCount = layersCounts?.image;
  const engraveLayerCount = layersCounts?.engrave;
  const cutLayerCount = layersCounts?.cut;
  useEffect(() => {
    if (hasAssignedLayers) {
      const combined = composeLayeredMaterialRecommendation({
        layerRecs,
        counts: { image: imageLayerCount, engrave: engraveLayerCount, cut: cutLayerCount },
        engraveLayerStyle,
      });
      if (combined) applyRecommendationLayer(combined);
      else clearRecommendationLayer();
      return;
    }
    if (singleRec) {
      applyRecommendationLayer(singleRec);
    } else {
      clearRecommendationLayer();
    }
  }, [
    hasAssignedLayers,
    singleRec,
    layerRecs,
    imageLayerCount,
    engraveLayerCount,
    cutLayerCount,
    engraveLayerStyle,
    applyRecommendationLayer,
    clearRecommendationLayer,
  ]);

  const handleMaterialSelectChange = (selectValue) => {
    dirtyFormKeysRef.current.add("material");
    dirtyFormKeysRef.current.add("thickness_mm");
    const next = applyMaterialSelectChange({
      materials: materialLibrary,
      currentThickness: form.thickness_mm,
      selectValue,
      customMaterial: form.material,
    });
    setMaterialLibrary(next.materials);
    setMaterialMode(next.mode);
    setMaterialSelectValue(next.selectValue);
    setForm((current) => ({
      ...current,
      material: next.material,
      thickness_mm: next.thickness_mm,
    }));
  };

  const handleReturnToLibrary = () => {
    dirtyFormKeysRef.current.add("material");
    dirtyFormKeysRef.current.add("thickness_mm");
    const next = returnToLibrary({
      materials: materialLibrary,
      preferredMaterial: form.material,
      preferredThickness: form.thickness_mm,
    });
    setMaterialLibrary(next.materials);
    setMaterialMode(next.mode);
    setMaterialSelectValue(next.selectValue);
    setForm((current) => ({
      ...current,
      material: next.material,
      thickness_mm: next.thickness_mm,
    }));
  };

  return {
    materialLibrary,
    materialMode,
    isSurfaceOnlyLibMat,
    materialSelectValue,
    materialRefreshBusy,
    recPowerPct,
    recFeedMpm,
    recPasses,
    recPixelSizeMm,
    hasRec,
    recParamSource,
    layerRecs,
    bumpRecRefresh: () => setRecRefreshTick((n) => n + 1),
    applyHydratedMaterialForm,
    refreshMaterialLibrary,
    handleMaterialSelectChange,
    handleReturnToLibrary,
  };
}
