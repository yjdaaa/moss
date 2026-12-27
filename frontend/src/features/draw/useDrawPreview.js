import { useCallback, useEffect, useRef, useState } from "react";
import { postJson, uploadRawFile } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { blobToDataUrl } from "./blobToDataUrl.js";
import {
  computeSceneRevision,
  drawGenerationSignature,
  drawRasterImagePayload,
  drawVectorLayerFlags,
  isDrawPreviewStale,
  machineParamSignature,
  selectedElementIds,
  validateDrawDimensions,
} from "../../shared/engrave/drawConnection.js";
import {
  buildDrawPreviewRequest,
  drawLayersFillSignature,
  drawLayersSignature,
  resolveDrawLayersMembership,
  resolveLayerRecommendation,
  validateLayerParams,
} from "./drawLayers.js";
import {
  TIME_CALIBRATION_CHANGED_EVENT,
  fillResultNote,
  fillSettingsPayload,
  fillSettingsSignature,
  rasterScanPayload,
  rasterScanSignature,
  stripTimeCalibrationFromDrawResult,
  stripTimeCalibrationFromStatus,
} from "../../shared/materials/fillOptions.js";
import { applyPreviewFingerprintSuccess } from "../../shared/job/repeatSendGuard.js";
import { shouldRetryWithoutReplaceDraft } from "../../engrave/useEngravePreview.js";
import { manualParamsPayload } from "../../shared/engrave/workbenchParams.js";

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
  const draftIdRef = useRef("");
  const [invalidatedId, setInvalidatedId] = useState("");
  const [previewNote, setPreviewNote] = useState("");
  const [previewDetail, setPreviewDetail] = useState("");
  const [previewError, setPreviewError] = useState("");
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
  const inputKey = JSON.stringify([sceneRev, currentFormSig]);
  const inputRef = useRef(inputKey);
  inputRef.current = inputKey;
  const recordedOrigin = result?.result?.artifacts?.origin;
  const wrongOrigin = !result?.result?.registration && recordedOrigin && form.origin && recordedOrigin !== form.origin;
  const previewStale = Boolean(workflowId) && (
    wrongOrigin ||
    workflowId === invalidatedId || !previewSnap?.formSig ||
    isDrawPreviewStale(previewSnap, { sceneRev, formSig: currentFormSig })
  );
  const previewStaleRef = useRef(previewStale);
  previewStaleRef.current = previewStale;

  const web = result?.result?.web || {};
  const lab = result?.result?.draw_lab || {};
  const rawJobSummary = lab.job_summary || null;
  const jobSummary = rawJobSummary
    ? {
        ...rawJobSummary,
        thickness_mm: rawJobSummary.thickness_mm ?? rawJobSummary.requested_thickness_mm,
        power_scale:
          rawJobSummary.power_scale
          ?? result?.result?.artifacts?.actual_params?.power_scale
          ?? materialLibrary?.power_scale
          ?? 1000,
      }
    : null;

  const generatePreview = useCallback(async (automatic = false) => {
    const report = (message, options) => {
      setPreviewError(message);
      if (automatic !== true) void showAlertFn(message, options);
    };
    if (busy) {
      setStatus("正在导出并解算画板预览，请勿重复点击...");
      return;
    }
    if (workflowId && !previewStale && automatic !== true) {
      const ok = await showConfirmFn("当前画布和参数没有变化且已生成过预览，确认要重新生成吗？", {
        title: "重新生成确认",
        confirmText: "重新生成预览",
        cancelText: "保留当前预览",
      });
      if (!ok || inputRef.current !== inputKey) return;
    }
    setPreviewError("");
    setFramingNote?.("");
    const dimCheck = validateDrawDimensions(form, { maxWidthMm, maxHeightMm });
    if (dimCheck.error) {
      setStatus(`成品尺寸有误：${dimCheck.error}`);
      report(dimCheck.error, { title: "成品尺寸超出雕刻范围", tone: "warning" });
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
      report(manual.error, { title: "自定义参数不对", tone: "warning" });
      return;
    }

    if (hasAssignedLayers) {
      for (const [kind, label] of [["image", "图片雕刻"], ["engrave", "线条雕刻"], ["cut", "切割"]]) {
        if ((layersMembership.counts[kind] || 0) === 0) continue;
        const rec = resolveLayerRecommendation(kind, layerRecs);
        const checked = validateLayerParams(layersState[kind], rec);
        if (!checked.valid) {
          const msg = `${label}层参数有误：${checked.firstError}`;
          setStatus(msg);
          report(msg, { title: "图层参数不对", tone: "warning" });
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
      report(imagePayload.error, { title: "转图片设置不对", tone: "warning" });
      return;
    }
    if (!hasAssignedLayers && selectedOnly && modeSnapshot === "vector" && !vectorRasterFallback && selection.length === 0) {
      setStatus("请先在画布上选中要刻的图形，或取消“只刻选中的图形”");
      report("请先在画布上选中要刻的图形（可框选或按住 Shift 多选），或取消勾选“只刻选中的图形”。", {
        title: "没有选中图形",
        tone: "warning",
      });
      return;
    }
    if (fillPayload.error) {
      setStatus(`填充设置有误：${fillPayload.error}`);
      report(fillPayload.error, { title: "填充设置不对", tone: "warning" });
      return;
    }
    const actionSeq = ++previewActionSeqRef.current;
    previewBusySeqRef.current = actionSeq;
    setBusy(true);
    const outdated = () => previewActionSeqRef.current !== actionSeq || inputRef.current !== inputKey;
    if (automatic !== true) setStatus("导出画板中...");
    try {
      const liveSceneElements = excalidrawAPI?.getSceneElements?.() || canvasElements;
      const liveMembership = resolveDrawLayersMembership(layersStateRef.current, liveSceneElements);
      const { blob, scene, activeElements, imageFrame, rasterBlob, rasterFrame } = await exportScene({
        forLaser: true,
        previewForm: form,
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
      if (outdated()) return;
      const built = buildDrawPreviewRequest({
        form,
        mode: modeSnapshot,
        effectiveVectorStyle,
        maxWidthMm,
        maxHeightMm,
        imageDataUrl: mainImageInput.dataUrl,
        imageFile: mainImageInput.file,
        imageFrame,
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
        report(built.error, { title: "图层设置不对", tone: "warning" });
        return;
      }
      if (automatic !== true) setStatus("上传并生成预览中...");
      const replaceId = draftIdRef.current || (result?.result?.draft ? workflowId : "");
      const request = (id) => postJsonFn("/api/draw/preview", {
        ...built.payload,
        origin: form.origin === "lower_left" ? "lower_left" : "center",
        draft: true,
        ...(id ? { replace_draft_id: id } : {}),
      });
      // 原子替换后旧编号可能已不存在，即使用户又撤销到原图也须重算。
      if (replaceId) setInvalidatedId(replaceId);
      let res = await request(replaceId);
      if (replaceId && !outdated() && shouldRetryWithoutReplaceDraft(res)) {
        draftIdRef.current = "";
        res = await request("");
      }
      // 迟到的草稿只保留可回收的编号，绝不展示或用于发送。
      if (res.ok && res.data?.success) {
        const record = res.data.result;
        draftIdRef.current = record?.draft === false ? "" : record?.workflow_id || "";
      }
      if (outdated()) return;
      const data = res.data || { success: false, result: `HTTP ${res.status}` };
      setJobStatusUnknown(false);
      setResult(data);
      const nextWorkflowId = res.ok && data.success
        ? data?.result?.workflow_id || data?.result?.workflow?.workflow_id || ""
        : "";
      setWorkflowId(nextWorkflowId);
      setConfirmOpen(false);
      if (res.ok && data.success) {
        setInvalidatedId("");
        setPreviewSnap({ sceneRev: revSnapshot, formSig: formSigSnapshot });
        onPreviewSuccessRef.current?.(data);
        const fingerprint = data?.result?.draw_lab?.content_fingerprint || "";
        setRepeatSend((current) => applyPreviewFingerprintSuccess(current, fingerprint));
        const artifacts = data.result?.artifacts || {};
        // 只提醒会影响结果的事；怎么填、怎么走这类细节放在“怎么刻 → 更多设置”里
        setPreviewNote([
          built.unassignedNotice,
          artifacts.layer_note,
          artifacts.auto_fitted
            ? `超出机器能刻的范围，已自动缩小到 ${Number(artifacts.width_mm).toFixed(1)} × ${Number(artifacts.height_mm).toFixed(1)} mm` : "",
          artifacts.vector_note,
          artifacts.route_note,
          artifacts.selection_note,
        ].filter(Boolean).join("；"));
        setPreviewDetail(fillResultNote(artifacts.fill_options, artifacts.removed_duplicates, artifacts.cut_options));
        if (automatic !== true) setStatus("预览已更新");
      } else {
        setPreviewError(typeof data.result === "string" ? data.result : "预览失败");
        setPreviewSnap(null);
        setStatus((typeof data.result === "string" && data.result) || "预览失败");
      }
    } catch (error) {
      if (outdated()) return;
      setPreviewError(String(error.message || error));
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
    inputKey,
    result,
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
    previewNote: workflowId && !previewStale ? previewNote : "",
    previewDetail: workflowId && !previewStale ? previewDetail : "",
    previewError: wrongOrigin && previewSnap?.formSig === currentFormSig
      ? "预览起点与画板设置不符，请重新生成。" : previewError,
    inputKey,
    currentFormSig,
    buildDrawFormSig,
    web,
    jobSummary,
    generatePreview,
  };
}
