import { useCallback, useEffect, useRef, useState } from "react";
import { postJson, uploadRawFile } from "../../api/client.js";
import { showAlert, showConfirm } from "../../appDialog.js";
import { blobToDataUrl } from "../../components/draw/useDrawBoardIO.js";
import {
  computeSceneRevision,
  drawGenerationSignature,
  drawRasterImagePayload,
  drawVectorLayerFlags,
  isDrawPreviewStale,
  machineParamSignature,
  selectedElementIds,
  validateDrawDimensions,
} from "../../drawConnection.js";
import {
  buildDrawPreviewRequest,
  drawLayersFillSignature,
  drawLayersSignature,
  resolveDrawLayersMembership,
  resolveLayerRecommendation,
  validateLayerParams,
} from "../../drawLayers.js";
import {
  TIME_CALIBRATION_CHANGED_EVENT,
  fillResultNote,
  fillSettingsPayload,
  fillSettingsSignature,
  rasterScanPayload,
  rasterScanSignature,
  stripTimeCalibrationFromDrawResult,
  stripTimeCalibrationFromStatus,
  timeEstimateNote,
} from "../../fillOptions.js";
import { applyPreviewFingerprintSuccess } from "../../repeatSendGuard.js";
import { manualParamsPayload } from "../../workbenchParams.js";

const RAW_UPLOAD_THRESHOLD_BYTES = 128 * 1024;

/**
 * 创作画板预览解算、签名过期判定与大图直传 Hook：
 * - `previewActionSeqRef`（作废迟到结果）与 `previewBusySeqRef`（busy 归谁复位）严格分离，
 *   采纳对位/调参递增 `previewActionSeqRef` 时不会卡死 `busy`；
 * - 大于等于 128 KiB 的导图走 `/api/upload/raw?purpose=draw`，失败自动退回内联 Base64；
 * - 成功后通过 `onPreviewSuccess` 回调交由视图决定后续动作（不再在逻辑层硬编码打开抽屉）。
 */
export function useDrawPreview({
  form,
  drawMode,
  engraveRoute,
  effectiveVectorStyle,
  vectorRasterFallback,
  engraveLayerStyle,
  customParams,
  customPower,
  customFeed,
  customPasses,
  selectedOnly,
  selectionKey,
  sceneRev,
  canvasElements,
  layersState,
  layersStateRef,
  layersMembership,
  hasAssignedLayers,
  layerRecs,
  airCapability,
  fillSettings,
  materialApplied,
  motionPayload,
  maxWidthMm,
  maxHeightMm,
  hasRec,
  recPowerPct,
  recFeedMpm,
  recPasses,
  recPixelSizeMm,
  recParamSource,
  materialLibrary,
  excalidrawAPI,
  exportScene,
  setStatus,
  setFramingNote,
  setJobStatusUnknown,
  setConfirmOpen,
  setRepeatSend,
  onPreviewSuccess = null,
  postJsonFn = postJson,
  uploadRawFileFn = uploadRawFile,
  blobToDataUrlFn = blobToDataUrl,
  showAlertFn = showAlert,
  showConfirmFn = showConfirm,
}) {
  const [busy, setBusy] = useState(false);
  const [workflowId, setWorkflowId] = useState("");
  const [result, setResult] = useState(null);
  const [previewSnap, setPreviewSnap] = useState(null);

  const workflowIdRef = useRef(workflowId);
  workflowIdRef.current = workflowId;
  const previewActionSeqRef = useRef(0);
  const previewBusySeqRef = useRef(0);
  const onPreviewSuccessRef = useRef(onPreviewSuccess);
  onPreviewSuccessRef.current = onPreviewSuccess;

  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const onTimeCalibrationChanged = () => {
      setResult((prev) => stripTimeCalibrationFromDrawResult(prev));
      setStatus((prev) => stripTimeCalibrationFromStatus(prev));
    };
    window.addEventListener(TIME_CALIBRATION_CHANGED_EVENT, onTimeCalibrationChanged);
    return () => window.removeEventListener(TIME_CALIBRATION_CHANGED_EVENT, onTimeCalibrationChanged);
  }, [setStatus]);

  const layersSig = drawLayersSignature(layersState, canvasElements, {
    layerRecs,
    airCapability,
    engraveVectorStyle: engraveLayerStyle,
  });

  const buildDrawFormSig = (customOverride = null) => {
    const useCustom = customOverride ? Boolean(customOverride.customParams) : customParams;
    const effPower = customOverride ? customOverride.customPower : customPower;
    const effFeed = customOverride ? customOverride.customFeed : customFeed;
    const effPasses = customOverride ? customOverride.customPasses : customPasses;
    return drawGenerationSignature({ ...form, vector_style: effectiveVectorStyle }, {
      enabled: !hasAssignedLayers && useCustom,
      power: effPower,
      feed: effFeed,
      passes: effPasses,
      presetParams: !hasAssignedLayers && hasRec
        ? `${recPowerPct}/${recFeedMpm}/${recPasses}${recPixelSizeMm != null ? `/${recPixelSizeMm}` : ""}`
        : "",
      pixelSizeMm: !hasAssignedLayers && hasRec ? recPixelSizeMm : null,
      vectorRasterFallback,
      workArea: `${maxWidthMm}x${maxHeightMm}`,
      targetKey: machineParamSignature(
        recParamSource,
        ...(hasAssignedLayers ? Object.values(layerRecs || {}).map((rec) => rec?.rawRec?.param_source) : []),
      ),
      ...(layersSig ? { layersSig } : {}),
      fill: hasAssignedLayers
        ? (() => {
            const sig = drawLayersFillSignature(fillSettings, {
              hasImageLayer: layersMembership.counts.image > 0,
              hasEngraveLayer: layersMembership.counts.engrave > 0,
              hasCutLayer: layersMembership.counts.cut > 0,
              engraveStyle: engraveLayerStyle,
            });
            return sig ? sig + JSON.stringify(motionPayload) : "";
          })()
        : drawMode === "vector" && !vectorRasterFallback
          ? fillSettingsSignature(fillSettings, drawVectorLayerFlags(effectiveVectorStyle)) + JSON.stringify(motionPayload) + (selectedOnly ? `|sel:${selectionKey}` : "")
          : drawMode === "raster" || vectorRasterFallback
            ? rasterScanSignature(fillSettings) + JSON.stringify(motionPayload)
            : "",
    }, hasAssignedLayers && layersMembership.counts.image > 0 ? "image" : engraveRoute);
  };

  const currentFormSig = buildDrawFormSig();
  const previewStale = Boolean(workflowId) && isDrawPreviewStale(previewSnap, {
    sceneRev,
    formSig: currentFormSig,
  });
  const previewStaleRef = useRef(previewStale);
  previewStaleRef.current = previewStale;

  const web = result?.result?.web || {};
  const lab = result?.result?.draw_lab || {};
  const rawJobSummary = lab.job_summary || null;
  const jobSummary = rawJobSummary
    ? {
        ...rawJobSummary,
        power_scale:
          rawJobSummary.power_scale
          ?? result?.result?.artifacts?.actual_params?.power_scale
          ?? materialLibrary?.power_scale
          ?? 1000,
      }
    : null;

  const generatePreview = useCallback(async () => {
    if (busy) {
      setStatus("正在导出并解算画板预览，请勿重复点击...");
      return;
    }
    if (workflowId && !previewStale) {
      const ok = await showConfirmFn("当前画布和参数没有变化且已生成过预览，确认要重新生成吗？", {
        title: "重新生成确认",
        confirmText: "重新生成预览",
        cancelText: "保留当前预览",
      });
      if (!ok) return;
    }
    setFramingNote?.("");
    const dimCheck = validateDrawDimensions(form, { maxWidthMm, maxHeightMm });
    if (dimCheck.error) {
      setStatus(`成品尺寸有误：${dimCheck.error}`);
      void showAlertFn(dimCheck.error, { title: "成品尺寸超出雕刻范围", tone: "warning" });
      return;
    }
    const manual = !hasAssignedLayers
      ? manualParamsPayload({
          enabled: customParams,
          powerPercent: customPower,
          feedRate: customFeed,
          passes: customPasses,
        })
      : null;
    if (manual?.error) {
      setStatus(`自定义参数有误：${manual.error}`);
      void showAlertFn(manual.error, { title: "自定义参数不对", tone: "warning" });
      return;
    }

    if (hasAssignedLayers) {
      for (const [kind, label] of [["image", "图片雕刻"], ["engrave", "矢量雕刻"], ["cut", "切割"]]) {
        if ((layersMembership.counts[kind] || 0) === 0) continue;
        const rec = resolveLayerRecommendation(kind, layerRecs);
        const checked = validateLayerParams(layersState[kind], rec);
        if (!checked.valid) {
          const msg = `${label}层参数有误：${checked.firstError}`;
          setStatus(msg);
          void showAlertFn(msg, { title: "图层参数不对", tone: "warning" });
          return;
        }
      }
    }

    const formSigSnapshot = currentFormSig;
    const modeSnapshot = drawMode;
    const fillPayload = hasAssignedLayers
      ? ((layersMembership.counts.engrave > 0 || layersMembership.counts.cut > 0)
        ? fillSettingsPayload(fillSettings, {
            withFill: layersMembership.counts.engrave > 0 && engraveLayerStyle === "fill",
            withCut: layersMembership.counts.cut > 0,
          })
        : layersMembership.counts.image > 0
          ? rasterScanPayload(fillSettings)
          : {})
      : modeSnapshot === "vector" && !vectorRasterFallback
        ? fillSettingsPayload(fillSettings, drawVectorLayerFlags(effectiveVectorStyle))
        : modeSnapshot === "raster" || vectorRasterFallback
          ? rasterScanPayload(fillSettings)
          : {};
    const imagePayload = (hasAssignedLayers ? layersMembership.counts.image > 0 : modeSnapshot === "raster")
      ? drawRasterImagePayload(form)
      : {};
    const selection = !hasAssignedLayers && selectedOnly && modeSnapshot === "vector" && !vectorRasterFallback
      ? selectedElementIds(excalidrawAPI?.getAppState?.())
      : [];
    if (imagePayload.error) {
      setStatus(`转图片设置有误：${imagePayload.error}`);
      void showAlertFn(imagePayload.error, { title: "转图片设置不对", tone: "warning" });
      return;
    }
    if (!hasAssignedLayers && selectedOnly && modeSnapshot === "vector" && !vectorRasterFallback && selection.length === 0) {
      setStatus("请先在画布上选中要刻的图形，或取消“只刻选中的图形”");
      void showAlertFn("请先在画布上选中要刻的图形（可框选或按住 Shift 多选），或取消勾选“只刻选中的图形”。", {
        title: "没有选中图形",
        tone: "warning",
      });
      return;
    }
    if (fillPayload.error) {
      setStatus(`填充设置有误：${fillPayload.error}`);
      void showAlertFn(fillPayload.error, { title: "填充设置不对", tone: "warning" });
      return;
    }
    const actionSeq = ++previewActionSeqRef.current;
    previewBusySeqRef.current = actionSeq;
    setBusy(true);
    setStatus("导出画板中...");
    try {
      const liveSceneElements = excalidrawAPI?.getSceneElements?.() || canvasElements;
      const liveMembership = resolveDrawLayersMembership(layersStateRef.current, liveSceneElements);
      const { blob, scene, activeElements, rasterBlob, rasterFrame } = await exportScene({
        forLaser: true,
        ...(liveMembership.hasAssignedLayers
          ? {
              exportElementsOverride: liveMembership.assignedElements,
              rasterLayerElements: liveMembership.members.image,
            }
          : {}),
      });
      const revSnapshot = computeSceneRevision(activeElements);
      const prepareImageInput = async (srcBlob, filename) => {
        if (!srcBlob) return { dataUrl: null, file: null };
        if (srcBlob.size >= RAW_UPLOAD_THRESHOLD_BYTES) {
          try {
            const uploaded = await uploadRawFileFn(srcBlob, filename, { purpose: "draw" });
            const savedPath = uploaded.ok && uploaded.data?.success ? uploaded.data.result?.file_path : "";
            if (savedPath) {
              return { dataUrl: null, file: savedPath };
            }
          } catch {
            // 直传异常时回退为内联 Base64，不阻断预览
          }
        }
        return { dataUrl: await blobToDataUrlFn(srcBlob), file: null };
      };
      const [mainImageInput, rasterImageInput] = await Promise.all([
        prepareImageInput(blob, "draw-canvas.png"),
        prepareImageInput(rasterBlob, "draw-raster-layer.png"),
      ]);
      if (previewActionSeqRef.current !== actionSeq) return;
      const built = buildDrawPreviewRequest({
        form,
        mode: modeSnapshot,
        effectiveVectorStyle,
        maxWidthMm,
        maxHeightMm,
        imageDataUrl: mainImageInput.dataUrl,
        imageFile: mainImageInput.file,
        scene,
        elements: activeElements,
        layersState: layersStateRef.current,
        layerRecs,
        airCapability,
        rasterImageDataUrl: rasterImageInput.dataUrl,
        rasterImageFile: rasterImageInput.file,
        rasterFrame,
        imagePayload,
        fillPayload,
        fillSettings,
        materialApplied,
        motionPayload,
        selection,
        manualParams: manual,
      });
      if (built.error) {
        setStatus(built.error);
        void showAlertFn(built.error, { title: "图层设置不对", tone: "warning" });
        return;
      }
      setStatus("上传并生成预览中...");
      const res = await postJsonFn("/api/draw/preview", built.payload);
      if (previewActionSeqRef.current !== actionSeq) return;
      const data = res.data || { success: false, result: `HTTP ${res.status}` };
      setJobStatusUnknown(false);
      setResult(data);
      const nextWorkflowId = res.ok && data.success
        ? data?.result?.workflow_id || data?.result?.workflow?.workflow_id || ""
        : "";
      setWorkflowId(nextWorkflowId);
      setConfirmOpen(false);
      if (res.ok && data.success) {
        setPreviewSnap({ sceneRev: revSnapshot, formSig: formSigSnapshot });
        onPreviewSuccessRef.current?.(data);
        const fingerprint = data?.result?.draw_lab?.content_fingerprint || "";
        setRepeatSend((current) => applyPreviewFingerprintSuccess(current, fingerprint));
        const artifacts = data.result?.artifacts || {};
        setStatus([
          data.result?.speech || "预览已生成",
          built.unassignedNotice ? `未归层元素提示：${built.unassignedNotice}` : "",
          artifacts.layer_note,
          artifacts.fit_note,
          artifacts.vector_note,
          artifacts.route_note,
          artifacts.selection_note,
          fillResultNote(artifacts.fill_options, artifacts.removed_duplicates, artifacts.cut_options),
          timeEstimateNote(artifacts.time_estimate),
        ].filter(Boolean).join("；"));
      } else {
        setPreviewSnap(null);
        setStatus((typeof data.result === "string" && data.result) || "预览失败");
      }
    } catch (error) {
      if (previewActionSeqRef.current !== actionSeq) return;
      setStatus(`失败：${error.message || error}`);
      setResult({ success: false, result: String(error.message || error) });
    } finally {
      if (previewBusySeqRef.current === actionSeq) {
        previewBusySeqRef.current = 0;
        setBusy(false);
      }
    }
  }, [
    airCapability,
    blobToDataUrlFn,
    busy,
    canvasElements,
    currentFormSig,
    customFeed,
    customParams,
    customPasses,
    customPower,
    drawMode,
    effectiveVectorStyle,
    engraveLayerStyle,
    excalidrawAPI,
    exportScene,
    fillSettings,
    form,
    hasAssignedLayers,
    layerRecs,
    layersMembership.counts,
    layersState,
    layersStateRef,
    materialApplied,
    maxHeightMm,
    maxWidthMm,
    motionPayload,
    postJsonFn,
    previewStale,
    selectedOnly,
    setConfirmOpen,
    setFramingNote,
    setJobStatusUnknown,
    setRepeatSend,
    setStatus,
    showAlertFn,
    showConfirmFn,
    uploadRawFileFn,
    vectorRasterFallback,
    workflowId,
  ]);

  return {
    busy,
    setBusy,
    workflowId,
    setWorkflowId,
    workflowIdRef,
    result,
    setResult,
    previewSnap,
    setPreviewSnap,
    previewStale,
    previewStaleRef,
    previewActionSeqRef,
    previewBusySeqRef,
    currentFormSig,
    buildDrawFormSig,
    web,
    jobSummary,
    generatePreview,
  };
}
