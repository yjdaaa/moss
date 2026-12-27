import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { machineParamSignature } from "../shared/engrave/drawConnection.js";
import {
  fillSettingsSignature,
  normalizeFillSettings,
  rasterScanSignature,
} from "../shared/materials/fillOptions.js";
import {
  normalizeNumericThickness,
  pickThicknessForMaterial,
} from "../shared/materials/materialSelectState.js";
import { applyImagePreset } from "../shared/materials/qualityPresets.js";
import { useEngraveRoute } from "../shared/engrave/useEngraveRoute.js";
import { useLaserMachineCalibration } from "../shared/engrave/useLaserMachineCalibration.js";
import { useTextOrigin } from "../shared/engrave/useTextOrigin.js";
import {
  DEFAULT_IMAGE_EXTRAS,
  imageModeFields,
  normalizeWorkbenchText,
  recentTaskLabel,
  resolveTextStyle,
  textBorderCutAllowed,
  workbenchInputSignature,
} from "../shared/engrave/workbenchParams.js";
import { useWorkbenchAssets } from "../components/workbench/useWorkbenchAssets.js";

function readLocal(key, fallback) {
  try {
    const val = globalThis.localStorage?.getItem(key);
    return val ?? fallback;
  } catch {
    return fallback;
  }
}

function writeLocal(key, value) {
  try {
    globalThis.localStorage?.setItem(key, String(value));
  } catch {
    // 存储受限时仅在当前会话生效
  }
}

function readInitialTextBorder(storageKey) {
  try {
    const saved = JSON.parse(readLocal(storageKey, "null"));
    if (saved && typeof saved === "object") {
      return {
        shape: String(saved.shape || "none"),
        double: Boolean(saved.double),
        cutBorder: Boolean(saved.cutBorder),
        boardWidthMm: String(saved.boardWidthMm ?? ""),
        boardHeightMm: String(saved.boardHeightMm ?? ""),
      };
    }
  } catch {
    // 记录损坏时回到无外框
  }
  return { shape: "none", double: false, cutBorder: false, boardWidthMm: "", boardHeightMm: "" };
}

/**
 * 雕刻草稿与输入状态 Hook（可挂在外壳层或工作台页）：
 * 统一持有文字 / 图片 / G-code 表单、材料厚度、自定义参数、上传拥有者序号与 blob 缩略图回收、
 * 历史回填、机器校准与材料推荐联动，以及输入签名计算。
 *
 * 弹层收起卸载后，只要本 hook 挂在外壳层，未刻完的草稿与在途上传结果都不会丢失。
 */
export function useEngraveDraft({
  connectionTarget = null,
  connectionStatus = null,
  networkHost = "",
  setNetworkHost = null,
  externalMcpStatus = null,
  addLog = null,
  initialTool = "text",
  persist = true,
  storagePrefix = "laser-forge",
  defaultImageOrigin = "lower_left",
  explicitImageOrigin = false,
  calibrationOverride = null,
  assetsOverride = null,
} = {}) {
  const keyPrefix = typeof storagePrefix === "string" && storagePrefix.trim() ? storagePrefix.trim() : "laser-forge";
  const storageKeys = useMemo(
    () => ({
      matKey: `${keyPrefix}-mat`,
      thickKey: `${keyPrefix}-thick`,
      textKey: `${keyPrefix}-text`,
      fontHeightKey: `${keyPrefix}-font-size`,
      textStyleKey: `${keyPrefix}-text-style`,
      textBorderKey: `${keyPrefix}-text-border`,
    }),
    [keyPrefix],
  );
  const safeLog = useCallback(
    (tag, message, level = "info") => {
      addLog?.(tag, message, level);
    },
    [addLog],
  );
  const noopSetHost = useCallback(() => {}, []);
  const stableSetNetworkHost = setNetworkHost || noopSetHost;

  // 连接目标按原始值稳定引用，防止父组件每次渲染传入新对象触发下游 effect 死循环
  const connMode = connectionTarget?.connection_mode || "network";
  const connPort = connectionTarget?.port ?? "";
  const connBaudrate = String(connectionTarget?.baudrate ?? "115200");
  const connHost = connectionTarget?.network_host ?? networkHost ?? "";
  const connTelnetPort = String(connectionTarget?.network_telnet_port ?? "23");
  const stableConnectionTarget = useMemo(
    () => ({
      connection_mode: connMode,
      port: connPort,
      baudrate: connBaudrate,
      network_host: connHost,
      network_telnet_port: connTelnetPort,
    }),
    [connMode, connPort, connBaudrate, connHost, connTelnetPort],
  );

  // 当前工具：text | image | gcode
  const [activeTool, setActiveTool] = useState(initialTool === "image" || initialTool === "gcode" ? initialTool : "text");

  // 文字输入与外框（按 storagePrefix 隔离本地草稿键，旧工作台与新创作会话互不覆盖）
  const [textContent, setTextContent] = useState(() =>
    persist ? normalizeWorkbenchText(readLocal(storageKeys.textKey, "MOSS")) || "MOSS" : "MOSS",
  );
  const [textBorder, setTextBorder] = useState(() =>
    persist
      ? readInitialTextBorder(storageKeys.textBorderKey)
      : { shape: "none", double: false, cutBorder: false, boardWidthMm: "", boardHeightMm: "" },
  );
  const [fontSizeMm, setFontSizeMm] = useState(() => {
    if (!persist) return 12;
    const saved = Number(readLocal(storageKeys.fontHeightKey, "12"));
    return Number.isFinite(saved) && saved >= 1 && saved <= 100 ? saved : 12;
  });
  const [textStyle, setTextStyle] = useState(() =>
    resolveTextStyle(persist ? readLocal(storageKeys.textStyleKey, "outline") : "outline").style,
  );

  // 对刀起点（r48）与雕刻路线（r45）：后端全局设置，手机只读端对刀起点仅本次生效
  const { origin: textOrigin, setOrigin: setTextOrigin, readOnly: textOriginReadOnly } = useTextOrigin();
  const {
    route: engraveRoute,
    setRoute: setEngraveRoute,
    saving: engraveRouteSaving,
    readOnly: engraveRouteReadOnly,
  } = useEngraveRoute();

  // 材料与厚度（新会话首次未写过独立键时只读继承一次已选材料，后续写入严格留在独立前缀下）
  const [selectedMaterial, setSelectedMaterial] = useState(() => {
    if (!persist) return "椴木";
    const own = keyPrefix !== "laser-forge" ? readLocal(storageKeys.matKey, "") : "";
    if (own) return own;
    return readLocal("laser-forge-mat", "椴木") || "椴木";
  });
  const [selectedThickness, setSelectedThickness] = useState(() => {
    if (!persist) return "3";
    const own = keyPrefix !== "laser-forge" ? readLocal(storageKeys.thickKey, "") : "";
    if (own) return normalizeNumericThickness(own, "3");
    return normalizeNumericThickness(readLocal("laser-forge-thick", "3"), "3");
  });
  const [imageEngravingMode, setImageEngravingMode] = useState("raster");

  // 机器行程、运动参数、填充/切割/扫描校准与走边框形状
  const internalCalibration = useLaserMachineCalibration(stableConnectionTarget);
  const calibration = calibrationOverride || internalCalibration;
  const {
    fillSettings,
    setFillSettings,
    updateFillSettings,
    applyRecommendationLayer,
    clearRecommendationLayer,
    maxWidthMm,
    maxHeightMm,
    motionPayload,
  } = calibration;

  // 历史回填遇到材料/模式切换触发异步推荐刷新时，把回填的填充设置叠在推荐之后
  const pendingRecallFillPatchRef = useRef(null);
  const applyRecommendationWithRecall = useCallback(
    (rec) => {
      applyRecommendationLayer(rec);
      const patch = pendingRecallFillPatchRef.current;
      if (patch) {
        pendingRecallFillPatchRef.current = null;
        setFillSettings((prev) => normalizeFillSettings({ ...prev, ...patch }));
      }
    },
    [applyRecommendationLayer, setFillSettings],
  );
  const clearRecommendationWithRecall = useCallback(() => {
    clearRecommendationLayer();
    const patch = pendingRecallFillPatchRef.current;
    if (patch) {
      pendingRecallFillPatchRef.current = null;
      setFillSettings((prev) => normalizeFillSettings({ ...prev, ...patch }));
    }
  }, [clearRecommendationLayer, setFillSettings]);
  const handleFillSettingsChange = useCallback(
    (next) => {
      pendingRecallFillPatchRef.current = null;
      updateFillSettings(next);
    },
    [updateFillSettings],
  );

  // 材料推荐、预览图 Blob URL 与 G-code 按需拉取
  const internalAssets = useWorkbenchAssets({
    selectedMaterial,
    setSelectedMaterial,
    selectedThickness,
    setSelectedThickness,
    activeTool,
    textStyle,
    engraveRoute,
    imageEngravingMode,
    networkHost: connHost,
    setNetworkHost: stableSetNetworkHost,
    connectionForm: stableConnectionTarget,
    connectionStatus,
    externalMcpStatus,
    applyRecommendationLayer: applyRecommendationWithRecall,
    clearRecommendationLayer: clearRecommendationWithRecall,
    addLog: safeLog,
  });
  const assets = assetsOverride || internalAssets;
  const {
    materials,
    surfaceOnlyMaterial,
    textStyleEffective,
    powerPercent,
    recommendedFeedRate,
    recommendedPasses,
    recommendedPixelSizeMm,
    hasRecommendation,
    paramSource,
    recommendedMidtoneGamma,
  } = assets;

  const textUsesFill = resolveTextStyle(textStyleEffective).textFill !== "outline";
  const textIsCut = resolveTextStyle(textStyleEffective).laserMode === "cut";
  // N3：“切下外框”勾选框隐藏（切割刻法或表面通用材质）时，签名与提交同步屏蔽 cutBorder / border_cut
  const canCutBorder = textBorderCutAllowed({ textIsCut, surfaceOnly: surfaceOnlyMaterial });
  const effectiveTextBorder = useMemo(
    () => (textBorder?.cutBorder && !canCutBorder ? { ...textBorder, cutBorder: false } : textBorder),
    [textBorder, canCutBorder],
  );

  // 上传序号与拥有者存活标志：切工具或收起弹层时不丢在途上传；移除、换文件、回填或卸载才作废
  const imageUploadSeqRef = useRef(0);
  const gcodeUploadSeqRef = useRef(0);
  const ownerMountedRef = useRef(true);
  useEffect(() => {
    ownerMountedRef.current = true;
    return () => {
      ownerMountedRef.current = false;
    };
  }, []);

  // 图片输入
  const [uploadedImagePath, setUploadedImagePath] = useState("");
  const [uploadedImageName, setUploadedImageName] = useState("");
  const [uploadedImageThumb, setUploadedImageThumb] = useState("");
  const [uploadedImageMeta, setUploadedImageMeta] = useState(null);
  // 统一回收本地 blob: 缩略图 URL，切换工具标签卸载子组件时不提前吊销
  useEffect(() => {
    const url = uploadedImageThumb;
    return () => {
      if (
        typeof url === "string"
        && url.startsWith("blob:")
        && typeof URL !== "undefined"
        && typeof URL.revokeObjectURL === "function"
      ) {
        URL.revokeObjectURL(url);
      }
    };
  }, [uploadedImageThumb]);

  const [imageWidthMm, setImageWidthMm] = useState("");
  const [imageHeightMm, setImageHeightMm] = useState("");
  const [imageMode, setImageMode] = useState("auto");
  const [imageOrigin, setImageOrigin] = useState(() => (defaultImageOrigin === "center" ? "center" : "lower_left"));
  const [imageExtras, setImageExtras] = useState(DEFAULT_IMAGE_EXTRAS);
  const [midtoneTouched, setMidtoneTouched] = useState(false);

  const setImageExtra = useCallback((key, value) => {
    setImageExtras((prev) => ({ ...prev, [key]: value }));
  }, []);
  const handleChangeMidtone = useCallback((value) => {
    setImageExtras((prev) => ({ ...prev, midtoneGamma: String(value) }));
    setMidtoneTouched(true);
  }, []);
  const handleResetMidtone = useCallback(() => {
    setImageExtras((prev) => ({ ...prev, midtoneGamma: "" }));
    setMidtoneTouched(false);
  }, []);
  const imageFields = useMemo(() => imageModeFields(imageMode), [imageMode]);
  const applyImageQualityPreset = useCallback(
    (key) => {
      const next = applyImagePreset(key);
      if (!next) return;
      setImageMode(next.imageMode);
      setImageExtras((prev) => ({ ...prev, intervalScale: next.intervalScale }));
    },
    [],
  );

  // G-code 输入
  const [uploadedGcodePath, setUploadedGcodePath] = useState("");
  const [uploadedGcodeName, setUploadedGcodeName] = useState("");

  // 这次自定义功率 / 速度 / 遍数（仅内存中生效，不改材料库）
  const [customParams, setCustomParams] = useState(false);
  const [customPower, setCustomPower] = useState("50");
  const [customFeed, setCustomFeed] = useState("1200");
  const [customPasses, setCustomPasses] = useState("1");

  // 仅联网 FluidNC 可用的“存到机器 SD 卡里刻”开关（仅发 confirm_send 时带 offline_sd）
  const [offlineSd, setOfflineSd] = useState(false);

  // 输入签名（任一影响刀路的输入改动后立即变化，供 previewStale 判定）
  const motionPayloadJson = useMemo(() => JSON.stringify(motionPayload), [motionPayload]);
  const signatureInputs = useMemo(
    () => ({
      activeTool,
      textContent,
      textBorder: effectiveTextBorder,
      fontSizeMm,
      textStyle: textStyleEffective,
      textOrigin,
      engraveRoute,
      fillSignature:
        (engraveRoute === "image"
          ? rasterScanSignature(fillSettings)
          : fillSettingsSignature(fillSettings, { withFill: textUsesFill, withCut: textIsCut }))
        + (textUsesFill ? motionPayloadJson : ""),
      uploadedImagePath,
      imageWidthMm,
      imageHeightMm,
      imageEngravingMode,
      imageMode,
      imageOrigin: explicitImageOrigin ? imageOrigin : "",
      imageExtras,
      midtoneTouched,
      machineMidtoneGamma: recommendedMidtoneGamma,
      scanSignature: rasterScanSignature(fillSettings) + motionPayloadJson,
      uploadedGcodePath,
      selectedMaterial,
      selectedThickness,
      customParams,
      customPower,
      customFeed,
      customPasses,
      presetParams: hasRecommendation
        ? `${powerPercent}/${recommendedFeedRate}/${recommendedPasses}${recommendedPixelSizeMm != null ? `/${recommendedPixelSizeMm}` : ""}`
        : "",
      pixelSizeMm: hasRecommendation ? recommendedPixelSizeMm : null,
      workArea: `${maxWidthMm}x${maxHeightMm}`,
      targetKey: machineParamSignature(paramSource),
    }),
    [
      activeTool,
      textContent,
      effectiveTextBorder,
      fontSizeMm,
      textStyleEffective,
      textOrigin,
      engraveRoute,
      fillSettings,
      textUsesFill,
      textIsCut,
      motionPayloadJson,
      uploadedImagePath,
      imageWidthMm,
      imageHeightMm,
      imageEngravingMode,
      imageMode,
      explicitImageOrigin,
      imageOrigin,
      imageExtras,
      midtoneTouched,
      recommendedMidtoneGamma,
      uploadedGcodePath,
      selectedMaterial,
      selectedThickness,
      customParams,
      customPower,
      customFeed,
      customPasses,
      hasRecommendation,
      powerPercent,
      recommendedFeedRate,
      recommendedPasses,
      recommendedPixelSizeMm,
      maxWidthMm,
      maxHeightMm,
      paramSource,
    ],
  );
  const currentSignature = useMemo(() => workbenchInputSignature(signatureInputs), [signatureInputs]);
  const signatureInputsRef = useRef(signatureInputs);
  signatureInputsRef.current = signatureInputs;

  // 仅在值真变化时写入当前前缀下的 localStorage，绝不覆写旧工作台草稿键
  const persistedRef = useRef({});
  useEffect(() => {
    if (!persist) return;
    const entries = [
      [storageKeys.matKey, selectedMaterial],
      [storageKeys.thickKey, selectedThickness],
      [storageKeys.textKey, textContent],
      ...(Number.isFinite(fontSizeMm) && fontSizeMm >= 1 && fontSizeMm <= 100
        ? [[storageKeys.fontHeightKey, String(fontSizeMm)]]
        : []),
      [storageKeys.textStyleKey, textStyle],
      [storageKeys.textBorderKey, JSON.stringify(textBorder)],
    ];
    for (const [key, val] of entries) {
      if (persistedRef.current[key] !== val) {
        persistedRef.current[key] = val;
        writeLocal(key, val);
      }
    }
  }, [persist, storageKeys, selectedMaterial, selectedThickness, textContent, fontSizeMm, textStyle, textBorder]);

  // 最近任务回填：只回填表单并要求重新出预览，绝不跳过预览直接发
  const recallFromWorkflow = useCallback(
    (recall, workflow) => {
      if (!recall) return;
      pendingRecallFillPatchRef.current = null;
      const notes = [];
      if (recall.tool) setActiveTool(recall.tool);
      if (recall.text != null) setTextContent(recall.text);
      if (recall.fontSizeMm) setFontSizeMm(recall.fontSizeMm);
      if (recall.textStyle) setTextStyle(recall.textStyle);
      if (recall.textOrigin) setTextOrigin(recall.textOrigin);
      if (recall.textBorder) setTextBorder(recall.textBorder);
      if (recall.engraveRoute && recall.engraveRoute !== engraveRoute) {
        if (engraveRouteReadOnly) {
          notes.push("只读终端不能切换雕刻路线，保持当前路线");
        } else {
          void setEngraveRoute(recall.engraveRoute);
        }
      }
      if (recall.imagePath != null) {
        imageUploadSeqRef.current += 1;
        setUploadedImagePath(recall.imagePath);
        setUploadedImageName(recall.imageName || recall.imagePath);
        setUploadedImageThumb("");
        setUploadedImageMeta(null);
      }
      if (recall.imageWidthMm != null) setImageWidthMm(recall.imageWidthMm);
      if (recall.imageHeightMm != null) setImageHeightMm(recall.imageHeightMm);
      if (recall.imageEngravingMode) setImageEngravingMode(recall.imageEngravingMode);
      if (recall.imageMode) setImageMode(recall.imageMode);
      if (explicitImageOrigin && (workflow?.input?.origin === "center" || workflow?.input?.origin === "lower_left")) {
        setImageOrigin(workflow.input.origin);
      }
      if (recall.imageExtras) {
        const explicitRequestMidtone =
          workflow?.artifacts?.midtone_gamma_source === "request"
          && workflow?.input?.midtone_gamma != null
          && Number.isFinite(Number(workflow.input.midtone_gamma));
        if (explicitRequestMidtone) {
          setImageExtras({ ...recall.imageExtras, midtoneGamma: String(workflow.input.midtone_gamma) });
          setMidtoneTouched(true);
        } else {
          setImageExtras(recall.imageExtras);
          setMidtoneTouched(Boolean(recall.imageExtras.midtoneGamma));
        }
      }
      if (recall.gcodePath != null) {
        gcodeUploadSeqRef.current += 1;
        setUploadedGcodePath(recall.gcodePath);
        setUploadedGcodeName(recall.gcodeName || recall.gcodePath);
      }
      let nextMaterial = selectedMaterial;
      let nextThickness = selectedThickness;
      if (recall.material) {
        const hit = materials.find((m) => m.name === recall.material);
        if (hit) {
          nextMaterial = hit.name;
          setSelectedMaterial(hit.name);
          const thick = pickThicknessForMaterial(hit, recall.thickness || selectedThickness);
          if (thick) {
            nextThickness = thick;
            setSelectedThickness(thick);
          }
          if (recall.thickness && thick && String(thick) !== String(recall.thickness)) {
            notes.push(`材料库里没有 ${recall.thickness} mm，已选 ${thick} mm`);
          }
        } else if (materials.length === 0) {
          // 首屏材料列表尚未返回时先按作品材料回填，待列表载入后由资产层自动校对
          nextMaterial = recall.material;
          setSelectedMaterial(recall.material);
          if (recall.thickness) {
            const normThick = normalizeNumericThickness(recall.thickness, selectedThickness);
            nextThickness = normThick;
            setSelectedThickness(normThick);
          }
        } else {
          notes.push(`材料库里已没有“${recall.material}”，材料保持不变`);
        }
      }
      if (recall.fillSettingsPatch && Object.keys(recall.fillSettingsPatch).length > 0) {
        const recQueryChanged =
          (recall.tool && recall.tool !== activeTool)
          || nextMaterial !== selectedMaterial
          || String(nextThickness) !== String(selectedThickness)
          || (recall.textStyle && recall.textStyle !== textStyle)
          || (recall.imageEngravingMode && recall.imageEngravingMode !== imageEngravingMode);
        if (recQueryChanged) {
          pendingRecallFillPatchRef.current = recall.fillSettingsPatch;
        }
        updateFillSettings({ ...fillSettings, ...recall.fillSettingsPatch });
      }
      if (recall.custom) {
        setCustomParams(true);
        setCustomPower(recall.custom.power);
        setCustomFeed(recall.custom.feed);
        setCustomPasses(recall.custom.passes);
      } else {
        setCustomParams(false);
      }
      safeLog(
        "PREVIEW",
        `已回填最近任务：${recentTaskLabel(workflow)}${notes.length ? `（${notes.join("；")}）` : ""}。请重新计算加工轨迹，开刻前仍需确认。`,
        notes.length ? "warn" : "info",
      );
    },
    [
      activeTool,
      engraveRoute,
      engraveRouteReadOnly,
      explicitImageOrigin,
      fillSettings,
      imageEngravingMode,
      materials,
      safeLog,
      selectedMaterial,
      selectedThickness,
      setEngraveRoute,
      setTextOrigin,
      textStyle,
      updateFillSettings,
    ],
  );

  const clearDraft = useCallback(() => {
    imageUploadSeqRef.current += 1;
    gcodeUploadSeqRef.current += 1;
    setTextContent("");
    setUploadedImagePath("");
    setUploadedImageName("");
    setUploadedImageThumb("");
    setUploadedImageMeta(null);
    setUploadedGcodePath("");
    setUploadedGcodeName("");
    setCustomParams(false);
    setOfflineSd(false);
  }, []);

  const hasDraftContent =
    activeTool === "text"
      ? Boolean(String(textContent || "").trim())
      : activeTool === "image"
        ? Boolean(uploadedImagePath)
        : Boolean(uploadedGcodePath);

  return {
    activeTool,
    setActiveTool,
    tool: activeTool,
    setTool: setActiveTool,
    textContent,
    setTextContent,
    textBorder,
    setTextBorder,
    canCutBorder,
    effectiveTextBorder,
    fontSizeMm,
    setFontSizeMm,
    textStyle,
    setTextStyle,
    textStyleEffective,
    textUsesFill,
    textIsCut,
    textOrigin,
    setTextOrigin,
    textOriginReadOnly,
    engraveRoute,
    setEngraveRoute,
    engraveRouteSaving,
    engraveRouteReadOnly,
    uploadedImagePath,
    setUploadedImagePath,
    uploadedImageName,
    setUploadedImageName,
    uploadedImageThumb,
    setUploadedImageThumb,
    uploadedImageMeta,
    setUploadedImageMeta,
    imageWidthMm,
    setImageWidthMm,
    imageHeightMm,
    setImageHeightMm,
    imageEngravingMode,
    setImageEngravingMode,
    imageMode,
    setImageMode,
    imageOrigin,
    setImageOrigin,
    explicitImageOrigin,
    imageExtras,
    setImageExtras,
    setImageExtra,
    midtoneTouched,
    setMidtoneTouched,
    handleChangeMidtone,
    handleResetMidtone,
    imageFields,
    applyImageQualityPreset,
    uploadedGcodePath,
    setUploadedGcodePath,
    uploadedGcodeName,
    setUploadedGcodeName,
    imageUploadSeqRef,
    gcodeUploadSeqRef,
    ownerMountedRef,
    selectedMaterial,
    setSelectedMaterial,
    selectedThickness,
    setSelectedThickness,
    customParams,
    setCustomParams,
    customPower,
    setCustomPower,
    customFeed,
    setCustomFeed,
    customPasses,
    setCustomPasses,
    offlineSd,
    setOfflineSd,
    calibration,
    handleFillSettingsChange,
    assets,
    signatureInputs,
    signatureInputsRef,
    currentSignature,
    hasDraftContent,
    recallFromWorkflow,
    clearDraft,
  };
}
