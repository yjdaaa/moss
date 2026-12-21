import React, { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Sparkles, X } from "lucide-react";
import { getJson, postJson } from "../../api/client.js";
import { hasDesktopSession } from "../../authSession.js";
import { cancelDrawAiRequest, generateDrawAiRequestId } from "../../aiProviders.js";
import {
  buildDrawAiGenerateRequest,
  DRAW_AI_DEFAULT_LONG_SIDE_MM,
  DRAW_AI_LAYER_LABELS,
  DRAW_AI_MAX_RESULTS,
  DRAW_AI_PRESETS,
  DRAW_AI_PROMPT_MAX,
  drawAiBitmapSizeMm,
  drawAiErrorMessage,
  drawAiPreset,
  drawAiReadiness,
} from "../../drawAiGenerate.js";
import { extractSvgVectors, svgDataUrl } from "../../svgImport.js";
import { isTopmostModalBackdrop } from "../AppDialog.jsx";
import { useModalFocusTrap } from "../useModalFocusTrap.js";
import { DrawAiSettingsPanel } from "./DrawAiSettingsPanel.jsx";
import { AiProviderRegistryPanel } from "./AiProviderRegistryPanel.jsx";

let resultSeq = 0;

/** 结果卡片的预览图：位图直接显示，SVG 先走「导入 SVG」同一套清洗再显示。 */
function resultPreview(result) {
  const output = result?.output || {};
  if (output.kind === "bitmap") return { src: output.image_data_url, error: "" };
  try {
    return { src: svgDataUrl(extractSvgVectors(output.svg).svg), error: "" };
  } catch (error) {
    return { src: "", error: error?.message || String(error) };
  }
}

/**
 * 创作画板「AI 生图」弹窗（DA-09b，设计 §2.1 / §2.2 / §2.6）：选预设 → 写描述 → 生成 1 张，可「再来一张」并排比较；
 * 黑白预设可拖阈值滑块用原图在本地重新处理（调 /api/draw/local-op，不再调用模型）；点「放到画布」由画板落图与归层。
 */
export function AiGenerateModal({
  open,
  onClose,
  workArea,
  rasterPxPerMm,
  onPlace,
  initialTab = undefined,
  initialRegistryView = "accounts",
  initialFocusSlot = "",
  registryLaunchNonce = 0,
}) {
  const [tab, setTab] = useState(
    initialTab === "registry" && !hasDesktopSession() ? "settings" : (initialTab || "generate"),
  );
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
  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const closeBtnRef = useRef(null);

  useModalFocusTrap({ backdropRef, dialogRef, initialFocusRef: closeBtnRef, enabled: open });

  const loadStatus = useCallback(async () => {
    const res = await getJson("/api/draw/ai-settings");
    if (res.ok && res.data?.success) {
      setStatus(res.data.result);
      return res.data.result;
    }
    setMessage(`读取模型设置失败：${drawAiErrorMessage(res)}`);
    return null;
  }, []);

  useEffect(() => {
    if (!open) {
      setTab("generate");
      return;
    }
    let cancelled = false;
    if (initialTab) {
      setTab(initialTab === "registry" && !hasDesktopSession() ? "settings" : initialTab);
    }
    void loadStatus().then((loaded) => {
      if (cancelled || !loaded) return;
      if (initialTab === "registry" && !(loaded.can_edit && hasDesktopSession())) {
        setTab("settings");
        return;
      }
      if (!initialTab && drawAiReadiness(loaded, presetId).openSettings) setTab("settings");
    });
    return () => {
      cancelled = true;
    };
    // 只在打开或外部跳转时切换初始标签
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialTab, registryLaunchNonce]);

  useEffect(() => () => {
    for (const timer of reprocessTimersRef.current.values()) clearTimeout(timer);
    if (activeRequestIdRef.current) {
      void cancelDrawAiRequest(activeRequestIdRef.current);
      activeRequestIdRef.current = "";
    }
    abortControllerRef.current?.abort();
    abortControllerRef.current = null;
  }, []);

  if (!open) return null;

  const desktopSessionActive = hasDesktopSession();
  const canOpenRegistry = Boolean(status?.can_edit) && desktopSessionActive;
  const readiness = drawAiReadiness(status, presetId);
  const preset = drawAiPreset(presetId);

  const enableDrawAiFromRegistry = async () => {
    const currentSettings = status?.settings || {};
    const res = await postJson("/api/draw/ai-settings", {
      settings: { ...currentSettings, enabled: true },
    });
    if (!res.ok || !res.data?.success) {
      setMessage(`开启 AI 生图失败：${drawAiErrorMessage(res)}`);
      return;
    }
    setStatus(res.data.result);
    setMessage("已开启 AI 生图，可以回「生成」页开始了");
  };

  const generate = async () => {
    if (!readiness.ready) {
      setMessage(readiness.reason);
      if (readiness.openSettings) setTab("settings");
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
    const res = await postJson(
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
    setResults((prev) => [{ id, result, threshold: 128, preview: resultPreview(result) }, ...prev].slice(0, DRAW_AI_MAX_RESULTS));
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
      void cancelDrawAiRequest(reqId);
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
        const res = await postJson("/api/draw/local-op", payload);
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

  return createPortal(
    <div
      ref={backdropRef}
      className="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !running) onClose();
      }}
    >
      <div
        ref={dialogRef}
        className="send-confirm-dialog draw-ai-modal"
        id="draw-ai-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="draw-ai-modal-title"
        onKeyDown={(e) => {
          if (e.key === "Escape" && isTopmostModalBackdrop(backdropRef.current) && !running) onClose();
        }}
      >
        <div className="confirm-heading">
          <h3 id="draw-ai-modal-title">
            <Sparkles size={16} aria-hidden="true" /> AI 生图
          </h3>
          <button ref={closeBtnRef} type="button" className="icon-button" onClick={onClose} aria-label="关闭 AI 生图" disabled={running}>
            <X size={16} />
          </button>
        </div>
        <div className="draw-ai-tabs" role="tablist">
          <button type="button" role="tab" id="draw-ai-tab-generate" aria-selected={tab === "generate"} className={`btn btn-ghost${tab === "generate" ? " is-active" : ""}`} onClick={() => setTab("generate")}>
            生成
          </button>
          <button type="button" role="tab" id="draw-ai-tab-settings" aria-selected={tab === "settings" || (tab === "registry" && !canOpenRegistry)} className={`btn btn-ghost${tab === "settings" || (tab === "registry" && !canOpenRegistry) ? " is-active" : ""}`} onClick={() => setTab("settings")}>
            模型设置
          </button>
          {canOpenRegistry ? (
            <button type="button" role="tab" id="draw-ai-tab-registry" aria-selected={tab === "registry"} className={`btn btn-ghost${tab === "registry" ? " is-active" : ""}`} onClick={() => setTab("registry")}>
              账号与模型
            </button>
          ) : null}
        </div>
        <div className="send-confirm-body draw-ai-body">
          {tab === "registry" && canOpenRegistry ? (
            <AiProviderRegistryPanel
              canEdit={canOpenRegistry}
              drawAiStatus={status}
              onEnableDrawAi={enableDrawAiFromRegistry}
              initialView={initialRegistryView}
              initialFocusSlot={initialFocusSlot}
              launchNonce={registryLaunchNonce}
              onRegistryChanged={() => {
                void loadStatus();
              }}
            />
          ) : tab === "registry" && !status && desktopSessionActive ? (
            <p className="draw-ai-muted">正在读取模型设置…</p>
          ) : tab === "settings" || tab === "registry" ? (
            <DrawAiSettingsPanel
              status={status}
              onOpenRegistry={canOpenRegistry ? () => setTab("registry") : undefined}
              onSaved={(next) => {
                setStatus(next);
                setMessage(drawAiReadiness(next, presetId).ready ? "模型已配好，可以回「生成」页开始了" : "");
              }}
            />
          ) : (
            <>
              <div className="draw-ai-presets" role="radiogroup" aria-label="工艺预设">
                {DRAW_AI_PRESETS.map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    role="radio"
                    aria-checked={p.id === presetId}
                    id={`draw-ai-preset-${p.id}`}
                    className={`draw-ai-preset${p.id === presetId ? " is-active" : ""}`}
                    onClick={() => setPresetId(p.id)}
                    disabled={running}
                  >
                    <strong>{p.label}</strong>
                    <span>{p.hint}</span>
                    <em>{DRAW_AI_LAYER_LABELS[p.layer]}层</em>
                  </button>
                ))}
              </div>
              <label className="draw-ai-field">
                <span>想要什么图案</span>
                <textarea
                  id="draw-ai-prompt"
                  rows={2}
                  maxLength={DRAW_AI_PROMPT_MAX}
                  value={prompt}
                  placeholder="例如：一只坐着的柴犬，侧面"
                  onChange={(e) => setPrompt(e.target.value)}
                  disabled={running}
                />
              </label>
              <label className="draw-ai-field draw-ai-field-inline">
                <span>落画布长边（mm）</span>
                <input
                  type="number"
                  id="draw-ai-long-side"
                  min="5"
                  max="1000"
                  value={longSide}
                  onChange={(e) => setLongSide(e.target.value)}
                  disabled={running}
                />
                <em>不超过幅面短边的 80%</em>
              </label>
              {presetId === "line_art" ? (
                <label className="checkbox-row draw-label">
                  <input
                    type="checkbox"
                    id="draw-ai-centerline"
                    checked={centerline}
                    onChange={(e) => setCenterline(e.target.checked)}
                    disabled={running}
                  />
                  转成单线矢量（放矢量雕刻层，沿线条中间刻一遍，不会刻成双线）
                </label>
              ) : null}
              {!readiness.ready && status ? (
                <p className="wb-stale-notice" id="draw-ai-not-ready" role="note">{readiness.reason}</p>
              ) : null}
              <div className="draw-ai-actions">
                <button type="button" id="draw-ai-generate" className="primary-button" onClick={generate} disabled={running || !status}>
                  {running ? "生成中…" : results.length ? "再来一张" : "生成"}
                </button>
                {running ? (
                  <button type="button" id="draw-ai-cancel" className="btn btn-ghost" onClick={cancel}>
                    取消
                  </button>
                ) : null}
              </div>
              {results.length ? (
                <div className="draw-ai-results" id="draw-ai-results">
                  {results.map((item) => {
                    const p = drawAiPreset(item.result.preset);
                    const canReprocess = item.result.output.kind === "bitmap" && Boolean(item.result.output.original_data_url);
                    const displaySize = item.result.output.kind === "bitmap" ? drawAiBitmapSizeMm(item.result) : item.result.size;
                    return (
                      <figure key={item.id} className="draw-ai-result" data-result-id={item.id}>
                        {item.preview.src ? (
                          <img src={item.preview.src} alt={`${p.label} 生成结果`} />
                        ) : (
                          <p className="draw-ai-muted">SVG 无法使用：{item.preview.error}</p>
                        )}
                        <figcaption>
                          {p.label} · {DRAW_AI_LAYER_LABELS[item.result.layer]}层 · {Number(displaySize.width_mm).toFixed(0)}×{Number(displaySize.height_mm).toFixed(0)} mm
                        </figcaption>
                        {canReprocess ? (
                          <label className="draw-ai-field draw-ai-field-inline">
                            <span>黑白阈值</span>
                            <input
                              type="range"
                              className="draw-ai-threshold"
                              min="1"
                              max="254"
                              value={item.threshold}
                              onChange={(e) => reprocess(item, Number(e.target.value))}
                            />
                          </label>
                        ) : null}
                        <button
                          type="button"
                          className="btn btn-ghost draw-ai-place"
                          disabled={Boolean(placing) || !item.preview.src || Boolean(item.pending)}
                          onClick={() => void place(item)}
                        >
                          {placing === item.id ? "放置中…" : item.pending ? "重新处理中…" : "放到画布"}
                        </button>
                      </figure>
                    );
                  })}
                </div>
              ) : null}
            </>
          )}
          {message ? <p className="draw-ai-message" id="draw-ai-message" role="status">{message}</p> : null}
        </div>
      </div>
    </div>,
    document.body,
  );
}
