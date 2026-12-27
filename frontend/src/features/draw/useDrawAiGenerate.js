import { useCallback, useEffect, useRef, useState } from "react";
import { cancelDrawAiRequest, generateDrawAiRequestId } from "../../shared/ai/aiProviders.js";
import { AI_REGISTRY_CHANGED_EVENT } from "../../shared/ai/aiRegistryStore.js";
import { getJson, postJson } from "../../api/client.js";
import { hasDesktopSession, isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import {
  DRAW_AI_DEFAULT_LONG_SIDE_MM,
  DRAW_AI_MAX_RESULTS,
  DRAW_AI_PRESETS,
  buildDrawAiGenerateRequest,
  drawAiBitmapSizeMm,
  drawAiErrorMessage,
  drawAiPreset,
  drawAiReadiness,
} from "./drawAiGenerate.js";
import { extractSvgVectors, svgDataUrl } from "../../shared/engrave/svgImport.js";

let resultSeq = 0;

/** 结果卡片的预览图：位图直接显示，SVG 先走「导入 SVG」同一套清洗再显示。 */
export function buildDrawAiResultPreview(result) {
  const output = result?.output || {};
  if (output.kind === "bitmap") return { src: output.image_data_url, error: "" };
  try {
    return { src: svgDataUrl(extractSvgVectors(output.svg).svg), error: "" };
  } catch (error) {
    return { src: "", error: error?.message || String(error) };
  }
}

/**
 * 创作画板「AI 生图」请求、取消、本地阈值重调与落画布逻辑 Hook：
 * - 不自动重试；结果最多保留 4 张；
 * - 黑白阈值重调走本地 `/api/draw/local-op`（0.3 秒防抖、按结果序号防旧回覆盖，重调期间标记 `pending` 禁止放置）；
 * - 卸载时自动取消在途云端请求并清理防抖计时器；
 * - 原地模型配置不属于本 Hook，由旧弹窗通过 `loadStatus` / `onNotReady` 组合。
 */
export function useDrawAiGenerate({
  open,
  workArea,
  rasterPxPerMm,
  onPlace,
  onNotReady = null,
  autoLoadOnOpen = true,
  getJsonFn = getJson,
  postJsonFn = postJson,
  cancelDrawAiRequestFn = cancelDrawAiRequest,
}) {
  const [status, setStatus] = useState(null);
  const [presetId, setPresetId] = useState(DRAW_AI_PRESETS[0].id);
  const [prompt, setPrompt] = useState("");
  const [longSide, setLongSide] = useState(String(DRAW_AI_DEFAULT_LONG_SIDE_MM));
  const [centerline, setCenterline] = useState(false);
  const [running, setRunning] = useState(false);
  const [message, setMessage] = useState("");
  const [results, setResults] = useState([]);
  const [placing, setPlacing] = useState("");

  const requestSeqRef = useRef(0);
  const activeRequestIdRef = useRef("");
  const abortControllerRef = useRef(null);
  const reprocessTimersRef = useRef(new Map());
  const reprocessSeqRef = useRef(new Map());

  const loadStatus = useCallback(async () => {
    const res = await getJsonFn("/api/draw/ai-settings");
    if (res.ok && res.data?.success) {
      setStatus(res.data.result);
      return res.data.result;
    }
    setMessage(`读取模型状态失败：${drawAiErrorMessage(res)}`);
    return null;
  }, [getJsonFn]);

  useEffect(() => {
    if (!open || !autoLoadOnOpen) return;
    void loadStatus();
  }, [open, autoLoadOnOpen, loadStatus]);

  useEffect(() => {
    if (!open || typeof window === "undefined") return undefined;
    const onRegistryChanged = () => {
      void loadStatus();
    };
    window.addEventListener(AI_REGISTRY_CHANGED_EVENT, onRegistryChanged);
    return () => window.removeEventListener(AI_REGISTRY_CHANGED_EVENT, onRegistryChanged);
  }, [open, loadStatus]);

  useEffect(() => {
    const reprocessTimers = reprocessTimersRef.current;
    return () => {
      for (const timer of reprocessTimers.values()) clearTimeout(timer);
      if (activeRequestIdRef.current) {
        void cancelDrawAiRequestFn(activeRequestIdRef.current);
        activeRequestIdRef.current = "";
      }
      abortControllerRef.current?.abort();
      abortControllerRef.current = null;
    };
  }, [cancelDrawAiRequestFn]);

  const desktopSessionActive = hasDesktopSession();
  const canEditModels = Boolean(status?.can_edit) && desktopSessionActive && !isReadOnlyReferenceClient();
  const readiness = drawAiReadiness(status, presetId);
  const preset = drawAiPreset(presetId);
  const neededSlot = presetId === "simple_svg" ? "draw_text" : "draw_image";
  const neededLabel = presetId === "simple_svg" ? "文字" : "生图";
  const neededChannel = presetId === "simple_svg" ? status?.draw_text : status?.draw_image;
  const notReadyNotice = !status || readiness.ready
    ? ""
    : (() => {
        const missing = neededChannel?.reason
          || (neededChannel?.binding_mode === "unbound"
            ? (presetId === "simple_svg" ? "未设置文字与矢量模型" : "未设置生图模型")
            : "模型暂不可用");
        return canEditModels
          ? `${missing}，可在上方点击「${neededLabel}」原地选型。`
          : `${missing}，请在电脑端主窗口里配置模型。`;
      })();

  const generate = async () => {
    if (!readiness.ready) {
      setMessage("");
      onNotReady?.(neededSlot);
      return;
    }
    if (!prompt.trim()) {
      setMessage("先写一句想要的图案");
      return;
    }
    const seq = ++requestSeqRef.current;
    const reqId = generateDrawAiRequestId();
    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
    activeRequestIdRef.current = reqId;
    abortControllerRef.current = controller;
    setRunning(true);
    setMessage(`正在生成「${preset.label}」，一般要 10～60 秒…`);
    const res = await postJsonFn(
      "/api/draw/ai-generate",
      buildDrawAiGenerateRequest({
        preset: presetId,
        prompt,
        longSideMm: longSide,
        workArea,
        rasterPxPerMm,
        centerline,
        requestId: reqId,
      }),
      { timeoutMs: 120_000, signal: controller?.signal },
    );
    if (seq !== requestSeqRef.current) return;
    activeRequestIdRef.current = "";
    abortControllerRef.current = null;
    setRunning(false);
    if (!res.ok || !res.data?.success) {
      setMessage(`生成失败：${drawAiErrorMessage(res)}`);
      return;
    }
    const result = res.data.result;
    const id = `r${++resultSeq}`;
    setResults((prev) => [{ id, result, threshold: 128, preview: buildDrawAiResultPreview(result) }, ...prev].slice(0, DRAW_AI_MAX_RESULTS));
    setMessage((result.warnings || []).join("；") || "生成好了，满意就点「放到画布」");
  };

  const cancel = () => {
    const reqId = activeRequestIdRef.current;
    activeRequestIdRef.current = "";
    requestSeqRef.current += 1;
    abortControllerRef.current?.abort();
    abortControllerRef.current = null;
    setRunning(false);
    setMessage("已取消等待（云端已受理的异步生图可能仍计费）");
    if (reqId) {
      void cancelDrawAiRequestFn(reqId);
    }
  };

  // 阈值滑块：防抖 0.3 秒后用原图本地重调；每张结果带序号，迟到的旧回复丢掉；重调完成前不让放到画布
  const reprocess = (item, threshold) => {
    const seq = (reprocessSeqRef.current.get(item.id) || 0) + 1;
    reprocessSeqRef.current.set(item.id, seq);
    setResults((prev) => prev.map((r) => (r.id === item.id ? { ...r, threshold, pending: true } : r)));
    const timers = reprocessTimersRef.current;
    clearTimeout(timers.get(item.id));
    timers.set(
      item.id,
      setTimeout(async () => {
        const payload = {
          image_data_url: item.result.output.original_data_url,
          size: item.result.size,
          action: "reprocess",
          threshold,
        };
        const ppm = Number(rasterPxPerMm);
        if (Number.isFinite(ppm) && ppm >= 1 && ppm <= 50) {
          payload.raster_px_per_mm = ppm;
        }
        const res = await postJsonFn("/api/draw/local-op", payload);
        if (reprocessSeqRef.current.get(item.id) !== seq) return;
        if (!res.ok || !res.data?.success) {
          setResults((prev) => prev.map((r) => (r.id === item.id ? { ...r, pending: false } : r)));
          setMessage(`重新处理失败：${drawAiErrorMessage(res)}`);
          return;
        }
        const bitmap = res.data.result.bitmap;
        const warnings = Array.isArray(res.data.result.warnings)
          ? res.data.result.warnings.filter(Boolean)
          : [];
        setResults((prev) =>
          prev.map((r) => {
            if (r.id !== item.id) return r;
            const output = { ...r.result.output, ...bitmap };
            const size = drawAiBitmapSizeMm({ size: r.result.size, output });
            return {
              ...r,
              pending: false,
              result: { ...r.result, output, size, stats: res.data.result.stats, warnings },
              preview: { src: bitmap.image_data_url, error: "" },
            };
          }),
        );
        setMessage(warnings.join("；"));
      }, 300),
    );
  };

  const place = async (item) => {
    setPlacing(item.id);
    try {
      const text = await onPlace(item.result);
      setMessage(text || "已放到画布");
    } catch (error) {
      setMessage(`放到画布失败：${error?.message || error}`);
    } finally {
      setPlacing("");
    }
  };

  return {
    status,
    loadStatus,
    canEditModels,
    readiness,
    preset,
    neededSlot,
    neededLabel,
    neededChannel,
    notReadyNotice,
    presetId,
    setPresetId,
    prompt,
    setPrompt,
    longSide,
    setLongSide,
    centerline,
    setCenterline,
    running,
    message,
    setMessage,
    results,
    placing,
    generate,
    cancel,
    reprocess,
    place,
  };
}
