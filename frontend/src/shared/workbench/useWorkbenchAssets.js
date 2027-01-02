import { useCallback, useEffect, useRef, useState } from "react";
import {
  DEFAULT_READ_TIMEOUT_MS,
  fetchPreviewBlobUrl,
  fetchPreviewText,
  getJson,
  resolveApiUrl,
} from "../../api/client.js";
import { isRemoteMode, readAuthToken } from "../api/authSession.js";
import { showAlert } from "../../ui/appDialog.js";
import { backendTargetMatchesLocal, connectionTargetKey } from "../device/deviceConnection.js";
import { effectiveTextStyle } from "../engrave/engraveRoute.js";
import {
  TIME_CALIBRATION_CHANGED_EVENT,
  fillResultNote,
  stripTimeCalibrationFromEstimate,
} from "../materials/fillOptions.js";
import { findRegisteredMachine, linkCheckTarget } from "../device/linkCheck.js";
import { pickThicknessForMaterial, subscribeMaterialsUpdated } from "../materials/materialSelectState.js";
import { extractWorkflowInfo } from "../../state/statusNormalize.js";
import { buildMaterialRecommendationQuery } from "../engrave/workbenchParams.js";

export function countNonEmptyLines(text) {
  if (!text) return 0;
  let count = 0;
  let lineHasNonSpace = false;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text.charCodeAt(i);
    if (ch === 10) {
      if (lineHasNonSpace) count += 1;
      lineHasNonSpace = false;
    } else if (ch !== 13 && ch !== 32 && ch !== 9) {
      lineHasNonSpace = true;
    }
  }
  if (lineHasNonSpace) count += 1;
  return count;
}

export function resolveArtifactGcodeLines(artifacts) {
  const reported = Number(artifacts?.gcode_lines);
  if (Number.isFinite(reported) && reported > 0) {
    return Math.trunc(reported);
  }
  return 0;
}

export async function loadWorkbenchPreviewUrl(imageFile, { remote, fetchBlobUrl, resolveUrl }) {
  if (!imageFile) return "";
  if (remote) {
    return await fetchBlobUrl(imageFile);
  }
  return resolveUrl(`/preview?path=${encodeURIComponent(imageFile)}`);
}

/**
 * 雕刻工作台的材料列表/推荐工艺同步，以及预览图 Blob URL 生命周期与 G-code 文本加载。
 */
export function useWorkbenchAssets({
  selectedMaterial,
  setSelectedMaterial,
  selectedThickness,
  setSelectedThickness,
  activeTool,
  textStyle,
  engraveRoute,
  imageEngravingMode,
  networkHost,
  setNetworkHost,
  connectionForm = null,
  connectionStatus = null,
  externalMcpStatus,
  applyRecommendationLayer,
  clearRecommendationLayer,
  addLog,
}) {
  const [materials, setMaterials] = useState([]);
  const currentMaterialObj = materials.find((m) => m.name === selectedMaterial);
  const availableThicknesses = currentMaterialObj
    ? (Array.isArray(currentMaterialObj.thicknesses) ? currentMaterialObj.thicknesses.filter((t) => Number(t) > 0) : [])
    : [1, 2, 3, 5];
  const surfaceOnlyMaterial = Boolean(currentMaterialObj && availableThicknesses.length === 0 && currentMaterialObj.surface);
  const textStyleEffective = effectiveTextStyle(textStyle, engraveRoute, { surfaceOnly: surfaceOnlyMaterial });
  const [powerPercent, setPowerPercent] = useState(50);
  const [recommendedFeedRate, setRecommendedFeedRate] = useState(1800);
  const [recommendedPasses, setRecommendedPasses] = useState(1);
  const [recommendedPixelSizeMm, setRecommendedPixelSizeMm] = useState(null);
  const [hasRecommendation, setHasRecommendation] = useState(true);
  const [settledRecommendationKey, setSettledRecommendationKey] = useState("");
  const [paramSource, setParamSource] = useState(null);
  const [recommendedMidtoneGamma, setRecommendedMidtoneGamma] = useState(null);
  const [machinesStatus, setMachinesStatus] = useState(null);
  const [recRefreshTick, setRecRefreshTick] = useState(0);
  const [mcpStatus, setMcpStatus] = useState(null);

  const currentTarget = connectionForm ? linkCheckTarget(connectionForm) : "";
  const currentTargetKey = connectionForm ? connectionTargetKey(connectionForm) : "";
  const isCurrentTargetConnected = Boolean(
    connectionStatus?.connected
    && Boolean(currentTarget)
    && (
      !connectionStatus.targetKey
      || (Boolean(currentTargetKey) && backendTargetMatchesLocal(connectionStatus.targetKey, currentTargetKey))
    ),
  );
  const registeredMachine = isCurrentTargetConnected
    ? findRegisteredMachine(machinesStatus, currentTarget)
    : null;
  const connectedMachine = registeredMachine && currentTarget
    ? { ...registeredMachine, target: currentTarget }
    : null;

  const selectedMaterialRef = useRef(selectedMaterial);
  const selectedThicknessRef = useRef(selectedThickness);
  selectedMaterialRef.current = selectedMaterial;
  selectedThicknessRef.current = selectedThickness;

  const [previewUrl, setPreviewUrl] = useState("");
  const [gcodeText, setGcodeTextState] = useState("");
  const [gcodeLineCount, setGcodeLineCount] = useState(0);
  const [gcodeLoading, setGcodeLoading] = useState(false);
  const [timeEstimate, setTimeEstimate] = useState(null);
  const [dimensions, setDimensions] = useState(null);
  const [fitNote, setFitNote] = useState("");
  const [fillNote, setFillNote] = useState("");
  const [routeNote, setRouteNote] = useState("");

  const mountedRef = useRef(true);
  const previewBlobUrlRef = useRef("");
  const workflowAssetSeqRef = useRef(0);
  const gcodeFileRef = useRef("");
  const gcodeLabelRef = useRef("");
  const gcodeTextRef = useRef("");
  const gcodePromiseRef = useRef(null);

  const setGcodeText = useCallback((nextText) => {
    const text = typeof nextText === "string" ? nextText : "";
    gcodeTextRef.current = text;
    setGcodeTextState(text);
    if (text) {
      setGcodeLineCount((prev) => (prev > 0 ? prev : countNonEmptyLines(text)));
    }
  }, []);

  const ensureGcodeText = useCallback(async ({ silent = false } = {}) => {
    if (gcodeTextRef.current) return gcodeTextRef.current;
    const file = gcodeFileRef.current;
    if (!file) return "";
    if (gcodePromiseRef.current) return gcodePromiseRef.current;

    const assetSeq = workflowAssetSeqRef.current;
    const label = gcodeLabelRef.current;
    setGcodeLoading(true);
    const pending = fetchPreviewText(file)
      .then((preview) => {
        if (!mountedRef.current || workflowAssetSeqRef.current !== assetSeq) return "";
        if (!preview.ok) {
          gcodeTextRef.current = "";
          setGcodeTextState("");
          if (!silent) {
            addLog("PREVIEW", `G-code 刀路读取失败：${preview.error}。请重新生成预览后再试。`, "error");
            void showAlert(`${preview.error}。工作流 ${label || file} 的刀路文件无法读取，请重新生成预览。`, {
              title: "刀路读取失败",
              tone: "error",
            });
          }
          return "";
        }
        const text = preview.text || "";
        gcodeTextRef.current = text;
        setGcodeTextState(text);
        setGcodeLineCount((prev) => (prev > 0 ? prev : countNonEmptyLines(text)));
        return text;
      })
      .finally(() => {
        if (workflowAssetSeqRef.current === assetSeq) {
          gcodePromiseRef.current = null;
          if (mountedRef.current) setGcodeLoading(false);
        }
      });
    gcodePromiseRef.current = pending;
    return pending;
  }, [addLog]);

  const applyPreviewUrl = useCallback((nextUrl) => {
    const prev = previewBlobUrlRef.current;
    if (prev && prev !== nextUrl && prev.startsWith("blob:")) {
      URL.revokeObjectURL(prev);
    }
    if (!mountedRef.current) {
      if (nextUrl && nextUrl.startsWith("blob:")) {
        URL.revokeObjectURL(nextUrl);
      }
      previewBlobUrlRef.current = "";
      return;
    }
    previewBlobUrlRef.current = nextUrl && nextUrl.startsWith("blob:") ? nextUrl : "";
    setPreviewUrl(nextUrl || "");
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (previewBlobUrlRef.current && previewBlobUrlRef.current.startsWith("blob:")) {
        URL.revokeObjectURL(previewBlobUrlRef.current);
        previewBlobUrlRef.current = "";
      }
    };
  }, []);

  const loadMaterials = useCallback(async () => {
    const res = await getJson("/api/ui/material-options", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
    if (res.ok && res.data?.success) {
      const list = res.data.result?.materials || [];
      setMaterials(list);
      const curMat = selectedMaterialRef.current;
      const curThick = selectedThicknessRef.current;
      if (list.length > 0) {
        const hit = list.find((m) => m.name === curMat) || list[0];
        if (hit.name !== curMat) {
          setSelectedMaterial(hit.name);
        }
        const nextThick = pickThicknessForMaterial(hit, curThick);
        if (nextThick && nextThick !== String(curThick)) {
          setSelectedThickness(nextThick);
        }
      }
      setRecRefreshTick((n) => n + 1);
    }
  }, [setSelectedMaterial, setSelectedThickness]);

  const startupRef = useRef(null);
  useEffect(() => {
    startupRef.current = {
      loadMaterials,
      loadRuntimeConfig: async () => {
        const res = await getJson("/api/ui/runtime-config", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
        if (res.ok && res.data?.success) {
          const conn = res.data.result?.connection;
          if (conn?.network?.default_host && !networkHost) {
            setNetworkHost(conn.network.default_host);
          }
        }
        if (!externalMcpStatus) {
          const sysRes = await getJson("/api/system/info", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
          if (sysRes.ok && sysRes.data?.success && sysRes.data?.result?.mcp) {
            setMcpStatus(sysRes.data.result.mcp);
          }
        }
      },
    };
  });

  useEffect(() => {
    const startup = startupRef.current;
    void startup.loadMaterials();
    void startup.loadRuntimeConfig();
    const unsubscribeMaterials = subscribeMaterialsUpdated(() => startupRef.current.loadMaterials());
    const onTimeCalibrationChanged = () => {
      setTimeEstimate((prev) => stripTimeCalibrationFromEstimate(prev));
      setRecRefreshTick((n) => n + 1);
    };
    window.addEventListener(TIME_CALIBRATION_CHANGED_EVENT, onTimeCalibrationChanged);
    return () => {
      unsubscribeMaterials();
      window.removeEventListener(TIME_CALIBRATION_CHANGED_EVENT, onTimeCalibrationChanged);
    };
  }, []);

  useEffect(() => {
    if (!isCurrentTargetConnected || !currentTarget) return undefined;
    let alive = true;
    getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS })
      .then((res) => {
        if (alive && res.ok && res.data?.success) {
          setMachinesStatus(res.data.result);
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [isCurrentTargetConnected, currentTarget, recRefreshTick]);

  // 推荐参数还在读：此时的功率、速度和填充设置可能马上会变，自动预览要等它。
  // 由“读完的是哪一次查询”推算而不是来回置位，回调引用变化引起的重读不会造成循环渲染
  const recommendationKey = JSON.stringify([
    selectedMaterial,
    selectedThickness,
    activeTool,
    textStyleEffective,
    imageEngravingMode,
    isCurrentTargetConnected ? currentTarget : "",
    recRefreshTick,
  ]);
  const recommendationPending =
    Boolean(selectedMaterial && selectedThickness) && settledRecommendationKey !== recommendationKey;

  useEffect(() => {
    let cancelled = false;
    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
    async function syncMaterialRecommendation() {
      if (!selectedMaterial || !selectedThickness) {
        setHasRecommendation(false);
        setParamSource(null);
        setRecommendedMidtoneGamma(null);
        setRecommendedPixelSizeMm(null);
        return;
      }
      const query = buildMaterialRecommendationQuery({
        material: selectedMaterial,
        thickness: selectedThickness,
        activeTool,
        textStyle: textStyleEffective,
        imageEngravingMode,
        target: isCurrentTargetConnected ? currentTarget : "",
      });
      const res = await getJson(`/api/ui/material-recommendation?${query.toString()}`, {
        signal: controller?.signal,
        timeoutMs: DEFAULT_READ_TIMEOUT_MS,
      });
      if (cancelled) return;
      // 与下面的参数更新同批生效：放行预览时签名已经是新参数
      setSettledRecommendationKey(recommendationKey);
      if (res.ok && res.data?.success && res.data.result) {
        const rec = res.data.result;
        if (rec.laser_max_power != null) setPowerPercent(Math.round(rec.laser_max_power / 10));
        if (rec.feed_rate != null) setRecommendedFeedRate(Math.round(rec.feed_rate));
        setRecommendedPasses(Math.max(1, Math.round(rec.passes || 1)));
        const px = Number(rec.pixel_size_mm);
        setRecommendedPixelSizeMm(rec.pixel_size_mm != null && Number.isFinite(px) && px > 0 ? px : null);
        setParamSource(
          isCurrentTargetConnected && rec.param_source && typeof rec.param_source === "object"
            ? rec.param_source
            : null,
        );
        const gamma = Number(rec.midtone_gamma);
        setRecommendedMidtoneGamma(
          rec.midtone_gamma != null && Number.isFinite(gamma) && gamma >= 0.4 && gamma <= 2.5 ? gamma : null,
        );
        setHasRecommendation(true);
        applyRecommendationLayer(rec);
      } else {
        setHasRecommendation(false);
        setParamSource(null);
        setRecommendedMidtoneGamma(null);
        setRecommendedPixelSizeMm(null);
        clearRecommendationLayer();
      }
    }
    void syncMaterialRecommendation();
    return () => {
      cancelled = true;
      controller?.abort();
    };
  }, [
    selectedMaterial,
    selectedThickness,
    activeTool,
    textStyleEffective,
    imageEngravingMode,
    currentTarget,
    isCurrentTargetConnected,
    connectionStatus?.connected,
    connectionStatus?.targetKey,
    recRefreshTick,
    recommendationKey,
    applyRecommendationLayer,
    clearRecommendationLayer,
  ]);

  const hydrateGeneratedWorkflowAssets = async (wf) => {
    const info = extractWorkflowInfo(wf);
    const artifacts = wf.artifacts || {};
    const assetSeq = ++workflowAssetSeqRef.current;
    gcodeFileRef.current = artifacts.gcode_file || "";
    gcodeLabelRef.current = info.jobId || wf.workflow_id || "";
    gcodeTextRef.current = "";
    gcodePromiseRef.current = null;
    setGcodeTextState("");
    setGcodeLoading(false);
    const reportedLines = resolveArtifactGcodeLines(artifacts);
    setGcodeLineCount(reportedLines);

    if (artifacts.image_file) {
      const nextUrl = await loadWorkbenchPreviewUrl(artifacts.image_file, {
        remote: isRemoteMode() || Boolean(readAuthToken()),
        fetchBlobUrl: fetchPreviewBlobUrl,
        resolveUrl: resolveApiUrl,
      });
      if (!mountedRef.current || workflowAssetSeqRef.current !== assetSeq) {
        if (typeof nextUrl === "string" && nextUrl.startsWith("blob:")) URL.revokeObjectURL(nextUrl);
        return;
      }
      applyPreviewUrl(nextUrl);
    }
    if (!mountedRef.current || workflowAssetSeqRef.current !== assetSeq) return;
    if (artifacts.gcode_file) {
      // 预览完成不再静默下载整份几十 MB 的 G-code 文本；行数由后端 artifacts.gcode_lines 直给，
      // 完整文本仅在用户打开「G 码行视图」或点击「导出 G-code」时按需拉取。
      const lineSummary = reportedLines > 0 ? `${reportedLines.toLocaleString()} 行 G-code, ` : "";
      const sha = wf.confirmation_snapshot?.gcode_sha256 || artifacts.gcode_sha256 || "";
      if (sha) {
        addLog("PREVIEW", `刀路解算完成: ${lineSummary}物理 SHA-256: ${String(sha).slice(0, 8)}... 已就绪`, "ok");
        addLog("HOST", `任务 [${info.jobId || wf.workflow_id}] 预览已就绪，可先走边框对位，确认后点击【开始雕刻】`, "info");
      } else if (artifacts.gcode_materializing) {
        addLog("PREVIEW", `预览与 3D 刀路已就绪: ${lineSummary}完整 .gcode 后台落盘中，发送或下载前将自动冻结并校验物理 SHA-256`, "ok");
        addLog("HOST", `任务 [${info.jobId || wf.workflow_id}] 预览已就绪，可继续调参或走边框；确认【开始雕刻】时后端自动完成落盘并校验物理 SHA-256`, "info");
      } else {
        addLog("PREVIEW", `刀路解算完成: ${lineSummary}后端未返回物理 SHA-256，摘要不可用`, "warn");
        addLog("HOST", `任务 [${info.jobId || wf.workflow_id}] 未确认刀路门禁，发送时由后端重新计算物理文件 SHA-256 校验`, "warn");
      }
    } else {
      addLog("PREVIEW", `加工预览已生成，工作流就绪: ${info.jobId || wf.workflow_id}`, "ok");
    }
    setTimeEstimate(artifacts.time_estimate || null);
    setFitNote(typeof artifacts.fit_note === "string" ? artifacts.fit_note : "");
    setFillNote(fillResultNote(artifacts.fill_options, artifacts.removed_duplicates, artifacts.cut_options));
    setRouteNote(typeof artifacts.route_note === "string" ? artifacts.route_note : "");
    if (Array.isArray(artifacts.warnings)) {
      for (const warn of artifacts.warnings) {
        if (typeof warn === "string" && warn.trim()) addLog("PREVIEW", warn.trim(), "warn");
      }
    }
    if (artifacts.width_mm && artifacts.height_mm) {
      setDimensions({ width: artifacts.width_mm, height: artifacts.height_mm, originNote: artifacts.origin_note || "" });
      if (artifacts.origin_note) addLog("HOST", artifacts.origin_note, "warn");
    } else {
      setDimensions(null);
    }
  };

  const hydrateDerivedWorkflowAssets = async (workflow, label) => {
    const assetSeq = ++workflowAssetSeqRef.current;
    const artifacts = workflow.artifacts || {};
    gcodeFileRef.current = artifacts.gcode_file || "";
    gcodeLabelRef.current = workflow.workflow_id || label || "";
    gcodeTextRef.current = "";
    gcodePromiseRef.current = null;
    setGcodeTextState("");
    setGcodeLoading(false);
    setGcodeLineCount(resolveArtifactGcodeLines(artifacts));

    const nextUrl = await loadWorkbenchPreviewUrl(artifacts.image_file, {
      remote: isRemoteMode() || Boolean(readAuthToken()),
      fetchBlobUrl: fetchPreviewBlobUrl,
      resolveUrl: resolveApiUrl,
    });
    if (!mountedRef.current || workflowAssetSeqRef.current !== assetSeq) {
      if (typeof nextUrl === "string" && nextUrl.startsWith("blob:")) URL.revokeObjectURL(nextUrl);
      return;
    }
    applyPreviewUrl(nextUrl);
    setTimeEstimate(artifacts.time_estimate || null);
    setFitNote(typeof artifacts.fit_note === "string" ? artifacts.fit_note : "");
    setFillNote(fillResultNote(artifacts.fill_options, artifacts.removed_duplicates, artifacts.cut_options));
    setRouteNote(typeof artifacts.route_note === "string" ? artifacts.route_note : "");
    setDimensions(
      artifacts.width_mm && artifacts.height_mm
        ? { width: artifacts.width_mm, height: artifacts.height_mm, originNote: artifacts.origin_note || "" }
        : null,
    );
    addLog("PREVIEW", `${label}已生成：${workflow.workflow_id}，尚未发送`, "ok");
    if (artifacts.origin_note) addLog("HOST", artifacts.origin_note, "warn");
    if (Array.isArray(artifacts.warnings)) {
      for (const warn of artifacts.warnings) {
        if (typeof warn === "string" && warn.trim()) addLog("PREVIEW", warn.trim(), "warn");
      }
    }
  };

  return {
    materials,
    currentMaterialObj,
    availableThicknesses,
    surfaceOnlyMaterial,
    textStyleEffective,
    powerPercent,
    recommendedFeedRate,
    recommendedPasses,
    recommendedPixelSizeMm,
    hasRecommendation,
    recommendationPending,
    paramSource,
    recommendedMidtoneGamma,
    connectedMachine,
    bumpRecRefresh: () => setRecRefreshTick((n) => n + 1),
    loadMaterials,
    mcpStatus,
    previewUrl,
    gcodeText,
    gcodeLineCount,
    gcodeLoading,
    ensureGcodeText,
    setGcodeText,
    timeEstimate,
    dimensions,
    fitNote,
    fillNote,
    routeNote,
    hydrateGeneratedWorkflowAssets,
    hydrateDerivedWorkflowAssets,
  };
}
