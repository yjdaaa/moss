import React, { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AlertTriangle, CheckCircle2, ChevronDown, ShieldAlert, SlidersHorizontal, Sparkles, X } from "lucide-react";
import { getJson, postJson } from "../../api/client.js";
import { showConfirm } from "../../appDialog.js";
import { hasDesktopSession, isReadOnlyReferenceClient } from "../../authSession.js";
import { cancelDrawAiRequest, generateDrawAiRequestId } from "../../aiProviders.js";
import { AI_REGISTRY_CHANGED_EVENT } from "../../aiRegistryStore.js";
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
import { InlineSlotConfigurator } from "../ai/InlineSlotConfigurator.jsx";

let resultSeq = 0;

const EMPTY_MODEL_DRAFT = Object.freeze({
  dirty: false,
  providerId: "",
  providerName: "",
  modelId: "",
  label: "",
});

const PENDING_MODEL_BLOCK_MSG = "你选了新模型但还没点「使用这个模型」，请先确认或取消后再生成";

const CHANNEL_ITEMS = Object.freeze([
  { key: "draw_image", label: "生图", panelTitle: "配置生图模型" },
  { key: "draw_edit", label: "改图", panelTitle: "配置参考改图模型" },
  { key: "draw_text", label: "文字", panelTitle: "配置文字与矢量模型" },
]);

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

function formatChannelPill(channel) {
  if (!channel || channel.binding_mode === "unbound") {
    return { ready: false, text: "未设置", detail: "未设置" };
  }
  if (channel.readiness === "ready") {
    const label = [channel.provider_name, channel.model].filter(Boolean).join(" · ") || "已就绪";
    return { ready: true, text: label, detail: `${label} · 已就绪` };
  }
  const statusText = channel.readiness === "disabled"
    ? "已停用"
    : channel.readiness === "invalid"
      ? "配置失效"
      : "未设置";
  const text = channel.model ? `${channel.model} · ${statusText}` : statusText;
  const detail = channel.reason ? `${statusText}（${channel.reason}）` : statusText;
  return { ready: false, text, detail };
}

/**
 * 创作画板「AI 生图」弹窗（DA-09b，设计 §2.1 / §2.2 / §2.6）：
 * 顶部紧凑展示「生图 / 改图 / 文字」当前模型状态条，点一下原地展开 InlineSlotConfigurator 选型，
 * 选完可一键收起回到画图；`active` 为假表示用户在别的页面，弹窗只隐藏不卸载（样式见 `data-draw-overlay`），填写与进行中的生成都保留；黑白预设支持本地阈值滑块重调（/api/draw/local-op，不再次调用云端模型）。
 */
export function AiGenerateModal({
  open,
  active = true,
  onClose,
  workArea,
  rasterPxPerMm,
  onPlace,
  initialConfigSlot = "",
  configSlotNonce = 0,
}) {
  const [status, setStatus] = useState(null);
  const [activeConfigSlot, setActiveConfigSlot] = useState("");
  const [pendingModelDraft, setPendingModelDraft] = useState(EMPTY_MODEL_DRAFT);
  const [confirmNudgeNonce, setConfirmNudgeNonce] = useState(0);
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
  const mountedRef = useRef(true);
  const openRef = useRef(open);
  openRef.current = open;

  useModalFocusTrap({ backdropRef, dialogRef, initialFocusRef: closeBtnRef, enabled: open && active });

  const handleModelDraftChange = useCallback((draft) => {
    if (!draft?.dirty) {
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
      setMessage((prev) => (prev === PENDING_MODEL_BLOCK_MSG ? "" : prev));
      return;
    }
    setPendingModelDraft({
      dirty: true,
      providerId: String(draft.providerId || ""),
      providerName: String(draft.providerName || ""),
      modelId: String(draft.modelId || ""),
      label: String(draft.label || ""),
    });
  }, []);

  const loadStatus = useCallback(async () => {
    const res = await getJson("/api/draw/ai-settings");
    if (res.ok && res.data?.success) {
      setStatus(res.data.result);
      return res.data.result;
    }
    setMessage(`读取模型状态失败：${drawAiErrorMessage(res)}`);
    return null;
  }, []);

  useEffect(() => {
    if (!open) {
      setActiveConfigSlot("");
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
      setConfirmNudgeNonce(0);
      return;
    }
    let cancelled = false;
    const desktopWritable = hasDesktopSession() && !isReadOnlyReferenceClient();
    const requestedSlot = initialConfigSlot === "draw_text" || initialConfigSlot === "draw_image" || initialConfigSlot === "draw_edit"
      ? initialConfigSlot
      : "";
    if (requestedSlot && desktopWritable) {
      setActiveConfigSlot(requestedSlot);
    }
    void loadStatus().then((loaded) => {
      if (cancelled || !loaded) return;
      const canEditNow = Boolean(loaded.can_edit) && desktopWritable;
      if (!canEditNow) {
        setActiveConfigSlot("");
        return;
      }
      if (requestedSlot) {
        setActiveConfigSlot(requestedSlot);
        return;
      }
      if (drawAiReadiness(loaded, presetId).openSettings) {
        setActiveConfigSlot(presetId === "simple_svg" ? "draw_text" : "draw_image");
      }
    });
    return () => {
      cancelled = true;
    };
    // 仅在弹窗打开或外部槽位跳转信号变化时初始化展开区
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialConfigSlot, configSlotNonce]);

  useEffect(() => {
    if (!open || typeof window === "undefined") return undefined;
    const onRegistryChanged = () => {
      void loadStatus();
    };
    window.addEventListener(AI_REGISTRY_CHANGED_EVENT, onRegistryChanged);
    return () => window.removeEventListener(AI_REGISTRY_CHANGED_EVENT, onRegistryChanged);
  }, [open, loadStatus]);

  useEffect(() => {
    if (!open || !activeConfigSlot) {
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
    }
  }, [open, activeConfigSlot]);

  useEffect(() => {
    mountedRef.current = true;
    const reprocessTimers = reprocessTimersRef.current;
    return () => {
      mountedRef.current = false;
      for (const timer of reprocessTimers.values()) clearTimeout(timer);
      if (activeRequestIdRef.current) {
        void cancelDrawAiRequest(activeRequestIdRef.current);
        activeRequestIdRef.current = "";
      }
      abortControllerRef.current?.abort();
      abortControllerRef.current = null;
    };
  }, []);

  if (!open) return null;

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

  const activeChannelMeta = CHANNEL_ITEMS.find((item) => item.key === activeConfigSlot) || null;
  const editUsesDedicatedMode = activeConfigSlot === "draw_edit" && status?.draw_image?.binding_mode === "registry_ref";
  const configSlotId = activeConfigSlot === "draw_text" ? "draw_text" : "draw_image";
  const configChannel = status?.[activeConfigSlot];

  const confirmDiscardModelDraft = async (actionNote, confirmText) => {
    const targetName = pendingModelDraft.label || pendingModelDraft.modelId;
    const body = targetName
      ? `放弃未确认的模型选择吗？你选中了「${targetName}」但还没点「使用这个模型」，${actionNote}。`
      : `放弃未确认的模型选择吗？${actionNote}。`;
    return showConfirm(body, {
      title: "放弃未确认的模型选择",
      tone: "warning",
      confirmText,
      cancelText: "留在这里",
      defaultFocus: "cancel",
    });
  };

  const toggleChannelConfig = (key) => {
    if (!canEditModels || running) return;
    const nextSlot = activeConfigSlot === key ? "" : key;
    if (!pendingModelDraft.dirty) {
      setActiveConfigSlot(nextSlot);
      return;
    }
    const isCollapsing = nextSlot === "";
    void (async () => {
      const ok = await confirmDiscardModelDraft(
        isCollapsing ? "收起配置区会放弃该选择" : "切换通道会放弃该选择",
        isCollapsing ? "放弃并收起" : "放弃并切换",
      );
      if (!ok || !mountedRef.current || !openRef.current) return;
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
      setMessage((prev) => (prev === PENDING_MODEL_BLOCK_MSG ? "" : prev));
      setActiveConfigSlot(nextSlot);
    })();
  };

  const collapseChannelConfig = () => {
    if (running) return;
    if (!pendingModelDraft.dirty) {
      setActiveConfigSlot("");
      return;
    }
    void (async () => {
      const ok = await confirmDiscardModelDraft("收起配置区会放弃该选择", "放弃并收起");
      if (!ok || !mountedRef.current || !openRef.current) return;
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
      setMessage((prev) => (prev === PENDING_MODEL_BLOCK_MSG ? "" : prev));
      setActiveConfigSlot("");
    })();
  };

  const requestClose = () => {
    if (running) return;
    if (!pendingModelDraft.dirty) {
      onClose?.();
      return;
    }
    void (async () => {
      const ok = await confirmDiscardModelDraft("关闭窗口会放弃该选择", "放弃并关闭");
      if (!ok || !mountedRef.current || !openRef.current) return;
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
      setMessage((prev) => (prev === PENDING_MODEL_BLOCK_MSG ? "" : prev));
      onClose?.();
    })();
  };

  const generate = async () => {
    if (pendingModelDraft.dirty) {
      setMessage(PENDING_MODEL_BLOCK_MSG);
      setConfirmNudgeNonce((n) => n + 1);
      return;
    }
    if (!readiness.ready) {
      setMessage("");
      if (canEditModels) setActiveConfigSlot(neededSlot);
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

  const modalNode = (
    <div
      ref={backdropRef}
      className="modal-backdrop"
      data-draw-overlay="true"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !running) requestClose();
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
          if (
            !e.defaultPrevented
            && !e.isComposing
            && e.keyCode !== 229
            && e.key === "Escape"
            && isTopmostModalBackdrop(backdropRef.current)
            && !document.querySelector('[data-testid="key-manager-drawer-root"]')
            && !running
          ) {
            e.preventDefault();
            requestClose();
          }
        }}
      >
        <div className="confirm-heading">
          <h3 id="draw-ai-modal-title">
            <Sparkles size={16} aria-hidden="true" /> AI 生图
          </h3>
          <button ref={closeBtnRef} type="button" className="icon-button" onClick={requestClose} aria-label="关闭 AI 生图" disabled={running}>
            <X size={16} />
          </button>
        </div>
        <div className="send-confirm-body draw-ai-body">
          {/* 顶部紧凑当前模型状态条：生图 / 改图 / 文字，点击原地展开选型 */}
          <div className="ai-inline-extra-card" id="draw-ai-model-bar" style={{ padding: "8px 10px", gap: "8px" }}>
            <div className="ai-inline-pills" role="group" aria-label="当前模型状态">
              {CHANNEL_ITEMS.map((item) => {
                const view = formatChannelPill(status?.[item.key]);
                const expanded = canEditModels && activeConfigSlot === item.key;
                if (!canEditModels) {
                  return (
                    <span
                      key={item.key}
                      id={`draw-ai-channel-${item.key}`}
                      data-channel-key={item.key}
                      data-channel-ready={view.ready ? "true" : "false"}
                      className="ai-inline-pill"
                      title={view.detail}
                      style={{ cursor: "default", padding: "0 10px" }}
                    >
                      {view.ready ? (
                        <CheckCircle2 size={13} className="ai-inline-ico-ok" aria-hidden="true" />
                      ) : (
                        <AlertTriangle size={13} className="ai-inline-ico-warn" aria-hidden="true" />
                      )}
                      <strong>{item.label}</strong>
                      <span className="mono" style={{ fontSize: "var(--ob-text-caption)", opacity: 0.9 }}>
                        {status ? view.text : "读取中…"}
                      </span>
                    </span>
                  );
                }
                return (
                  <button
                    key={item.key}
                    type="button"
                    id={`draw-ai-channel-${item.key}`}
                    data-channel-key={item.key}
                    data-channel-ready={view.ready ? "true" : "false"}
                    aria-expanded={expanded}
                    className={`ai-inline-pill${expanded ? " is-on" : ""}`}
                    title={`${view.detail}（点击原地调整）`}
                    disabled={running}
                    style={{ padding: "0 10px" }}
                    onClick={() => toggleChannelConfig(item.key)}
                  >
                    {view.ready ? (
                      <CheckCircle2 size={13} className="ai-inline-ico-ok" aria-hidden="true" />
                    ) : (
                      <AlertTriangle size={13} className="ai-inline-ico-warn" aria-hidden="true" />
                    )}
                    <strong>{item.label}</strong>
                    <span className="mono" style={{ fontSize: "var(--ob-text-caption)", opacity: 0.9 }}>
                      {status ? view.text : "读取中…"}
                    </span>
                    <ChevronDown
                      size={13}
                      aria-hidden="true"
                      style={{ transform: expanded ? "rotate(180deg)" : undefined, transition: "transform 0.16s" }}
                    />
                  </button>
                );
              })}
            </div>
            {status && !canEditModels ? (
              <div className="ai-inline-readonly-banner" id="draw-ai-readonly-note" role="note" style={{ padding: "6px 10px" }}>
                <ShieldAlert size={14} aria-hidden="true" />
                <span>模型与密钥仅支持在电脑端主窗口修改。</span>
              </div>
            ) : null}
          </div>

          {/* 按需原地展开的模型配置器（选完一键收起回到画图） */}
          {canEditModels && activeChannelMeta ? (
            <section className="ai-inline-extra-card" id="draw-ai-inline-config" aria-label={activeChannelMeta.panelTitle}>
              <div className="ai-inline-extra-head">
                <strong style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}>
                  <SlidersHorizontal size={14} aria-hidden="true" />
                  <span>{activeChannelMeta.panelTitle}</span>
                  {pendingModelDraft.dirty ? (
                    <span className="ob-pill ob-pill--warn draw-ai-draft-pill">待确认</span>
                  ) : null}
                </strong>
                <button
                  type="button"
                  id="draw-ai-config-collapse"
                  className="btn btn-ghost btn-sm"
                  onClick={collapseChannelConfig}
                >
                  收起，回到画图
                </button>
              </div>
              <InlineSlotConfigurator
                key={activeConfigSlot}
                slotId={configSlotId}
                forEdit={editUsesDedicatedMode}
                compact
                disabled={!canEditModels}
                onDraftChange={handleModelDraftChange}
                confirmNudgeNonce={confirmNudgeNonce}
                runtimeBinding={configChannel?.binding_mode === "registry_ref" ? {
                  valid: configChannel.readiness === "ready",
                  reason: configChannel.reason,
                  provider_id: configChannel.provider_id,
                  // 改图通道报告的是改图模型，与主模型不是一回事
                  model_id: activeConfigSlot === "draw_edit" ? undefined : configChannel.model,
                } : null}
                onChanged={() => {
                  void loadStatus();
                }}
              />
            </section>
          ) : null}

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
          {readiness.ready ? (
            <p className="draw-ai-muted">描述会发送给绑定的模型，可能产生费用。</p>
          ) : notReadyNotice ? (
            <p className="wb-stale-notice" id="draw-ai-not-ready" role="note">{notReadyNotice}</p>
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
          {message ? (
            <p
              className={`draw-ai-message${message === PENDING_MODEL_BLOCK_MSG ? " is-warn" : ""}`}
              id="draw-ai-message"
              role={message === PENDING_MODEL_BLOCK_MSG ? "alert" : "status"}
            >
              {message}
            </p>
          ) : null}
        </div>
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(modalNode, document.body)
    : modalNode;
}
