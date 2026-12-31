import React, { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, CheckCircle2, ChevronDown, X } from "lucide-react";
import { Button, Check, Chip, Field, IconButton, Range, Sheet, Warn } from "../../ui/index.js";
import { showConfirm } from "../../ui/appDialog.js";
import { hasDesktopSession, isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import {
  DRAW_AI_LAYER_LABELS,
  DRAW_AI_PRESETS,
  DRAW_AI_PROMPT_MAX,
  drawAiBitmapSizeMm,
  drawAiPreset,
} from "./drawAiGenerate.js";
import { useDrawAiGenerate } from "./useDrawAiGenerate.js";
import { InlineSlotConfigurator } from "../../shared/ai/components/InlineSlotConfigurator.jsx";
import { AiStyleSample } from "./AiStyleSamples.jsx";
import {
  DRAW_AI_CHANNEL_ITEMS,
  formatChannelPill,
  formatFooterModelSummary,
  formatSelectedPresetSummary,
} from "./aiGenerateView.js";
import "./aiGenerateModal.css";

const EMPTY_MODEL_DRAFT = Object.freeze({
  dirty: false,
  providerId: "",
  providerName: "",
  modelId: "",
  label: "",
});

/**
 * 创作画板「AI 生图」弹层（六种风格样图 + 底部合成“用谁生图 + 换模型”）：
 * - 首屏直接展示六种工艺风格样图、选中说明与落层、描述与长边输入、费用与外发提示；
 * - 没配好模型时首屏醒目写明并附一键「去配置」入口，点「换模型 / 查看模型」展开原来的三通道（生图 / 改图 / 文字）；
 * - 桌面主窗口在三通道面板内原地挂载 InlineSlotConfigurator（保留先选后确认与未确认草稿防丢）；
 * - `active` 为假表示用户在别的页面，弹层只隐藏不卸载，填写、草稿与进行中的生成都保留；
 * - 黑白预设支持本地阈值滑块重调（/api/draw/local-op，不再次调用云端模型）。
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
  const [modelPanelOpen, setModelPanelOpen] = useState(false);
  const [activeConfigSlot, setActiveConfigSlot] = useState("");
  const [pendingModelDraft, setPendingModelDraft] = useState(EMPTY_MODEL_DRAFT);
  const closeBtnRef = useRef(null);
  const mountedRef = useRef(true);
  const openRef = useRef(open);
  openRef.current = open;
  const canEditModelsRef = useRef(false);

  const {
    status,
    loadStatus,
    canEditModels,
    readiness,
    neededSlot,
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
    results,
    placing,
    generate,
    cancel,
    reprocess,
    place,
  } = useDrawAiGenerate({
    open,
    workArea,
    rasterPxPerMm,
    onPlace,
    autoLoadOnOpen: false,
    onNotReady: (slot) => {
      if (canEditModelsRef.current) {
        setModelPanelOpen(true);
        setActiveConfigSlot(slot);
      }
    },
  });
  canEditModelsRef.current = canEditModels;

  const handleModelDraftChange = useCallback((draft) => {
    if (!draft?.dirty) {
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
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

  useEffect(() => {
    if (!open) {
      setModelPanelOpen(false);
      setActiveConfigSlot("");
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
      return;
    }
    let cancelled = false;
    const desktopWritable = hasDesktopSession() && !isReadOnlyReferenceClient();
    const requestedSlot = initialConfigSlot === "draw_text" || initialConfigSlot === "draw_image" || initialConfigSlot === "draw_edit"
      ? initialConfigSlot
      : "";
    if (requestedSlot) {
      setModelPanelOpen(true);
      setActiveConfigSlot(desktopWritable ? requestedSlot : "");
    } else {
      setModelPanelOpen(false);
      setActiveConfigSlot("");
    }
    void loadStatus().then((loaded) => {
      if (cancelled || !loaded) return;
      const canEditNow = Boolean(loaded.can_edit) && desktopWritable;
      if (!canEditNow) {
        setActiveConfigSlot("");
        return;
      }
      if (requestedSlot) {
        setModelPanelOpen(true);
        setActiveConfigSlot(requestedSlot);
      }
    });
    return () => {
      cancelled = true;
    };
    // 仅在弹窗打开或外部槽位跳转信号变化时初始化展开区
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialConfigSlot, configSlotNonce]);

  useEffect(() => {
    if (!open || !modelPanelOpen || !activeConfigSlot) {
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
    }
  }, [open, modelPanelOpen, activeConfigSlot]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  if (!open) return null;

  const activeChannelMeta = DRAW_AI_CHANNEL_ITEMS.find((item) => item.key === activeConfigSlot) || null;
  const editUsesDedicatedMode = activeConfigSlot === "draw_edit" && status?.draw_image?.binding_mode === "registry_ref";
  const configSlotId = activeConfigSlot === "draw_text" ? "draw_text" : "draw_image";
  const configChannel = status?.[activeConfigSlot];
  const footerSummary = formatFooterModelSummary(status, presetId);
  const selectedHint = formatSelectedPresetSummary(presetId, { centerline });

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

  const openModelPanel = (slot = "") => {
    if (running) return;
    setModelPanelOpen(true);
    if (canEditModels) {
      setActiveConfigSlot(slot || neededSlot || "draw_image");
    } else {
      setActiveConfigSlot("");
    }
  };

  const toggleChannelConfig = (key) => {
    if (!canEditModels || running) return;
    const nextSlot = activeConfigSlot === key ? "" : key;
    if (!pendingModelDraft.dirty) {
      setActiveConfigSlot(nextSlot);
      if (!nextSlot) setModelPanelOpen(false);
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
      setActiveConfigSlot(nextSlot);
      if (!nextSlot) setModelPanelOpen(false);
    })();
  };

  const collapseChannelConfig = () => {
    if (running) return;
    if (!pendingModelDraft.dirty) {
      setActiveConfigSlot("");
      setModelPanelOpen(false);
      return;
    }
    void (async () => {
      const ok = await confirmDiscardModelDraft("收起配置区会放弃该选择", "放弃并收起");
      if (!ok || !mountedRef.current || !openRef.current) return;
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
      setActiveConfigSlot("");
      setModelPanelOpen(false);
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
      onClose?.();
    })();
  };

  const showForm = !modelPanelOpen;

  return (
    <Sheet
      open={open}
      active={active}
      sensitive
      onClose={requestClose}
      title="AI 生图"
      size="md"
      canClose={!running}
      initialFocusRef={closeBtnRef}
      backdropProps={{ "data-draw-overlay": "true" }}
      escapeCheck={(e) => (
        !e.defaultPrevented
        && !document.querySelector('[data-testid="key-manager-drawer-root"]')
      )}
      headerLeft={null}
      headerRight={
        <IconButton
          ref={closeBtnRef}
          shape="square"
          size="sm"
          label="关闭 AI 生图"
          disabled={running}
          onClick={requestClose}
        >
          <X aria-hidden="true" />
        </IconButton>
      }
      id="draw-ai-modal"
      className="m-draw-sheet m-draw-ai-sheet"
      bodyClassName="m-draw-ai-body"
      footer={showForm ? (
        <>
          <span className="m-draw-ai-foot-meta" id="draw-ai-footer-model">
            {footerSummary.fullLine}
          </span>
          <span className="m-draw-ai-foot-acts">
            {!readiness.ready && status && canEditModels ? (
              <Button
                id="draw-ai-setup-btn"
                variant="pri"
                disabled={running}
                onClick={() => openModelPanel(neededSlot)}
              >
                去选模型
              </Button>
            ) : (
              <>
                <Button
                  id="draw-ai-switch-model-btn"
                  variant="sec"
                  disabled={running}
                  onClick={() => openModelPanel(neededSlot)}
                >
                  {canEditModels ? "换模型" : "查看模型"}
                </Button>
                {running ? (
                  <Button id="draw-ai-cancel" variant="sec" onClick={cancel}>
                    取消
                  </Button>
                ) : null}
                <Button
                  id="draw-ai-generate"
                  variant="pri"
                  busy={running}
                  onClick={generate}
                  disabled={running || !status || (!readiness.ready && !canEditModels)}
                >
                  {running ? "生成中…" : results.length ? "再来一张" : "生成"}
                </Button>
              </>
            )}
          </span>
        </>
      ) : null}
    >
      {modelPanelOpen ? (
        <>
          <div className="m-draw-ai-model-bar" id="draw-ai-model-bar">
            <div className="m-draw-ai-panel-head">
              <h3 className="m-draw-ai-panel-title">
                {canEditModels ? "三个通道的模型设置" : "三个通道的模型状态"}
              </h3>
              <Button id="draw-ai-config-collapse" size="sm" variant="sec" onClick={collapseChannelConfig}>
                回到画图
              </Button>
            </div>
            <div className="m-draw-ai-channels" role="group" aria-label="当前模型状态">
              {DRAW_AI_CHANNEL_ITEMS.map((item) => {
                const view = formatChannelPill(status?.[item.key]);
                const expanded = canEditModels && activeConfigSlot === item.key;
                const statusIcon = view.ready
                  ? <CheckCircle2 size={14} className="m-draw-ai-ok" aria-hidden="true" />
                  : <AlertTriangle size={14} className="m-draw-ai-warn" aria-hidden="true" />;
                if (!canEditModels) {
                  return (
                    <Chip
                      key={item.key}
                      id={`draw-ai-channel-${item.key}`}
                      data-channel-key={item.key}
                      data-channel-ready={view.ready ? "true" : "false"}
                      tone={view.ready ? "ok" : "warn"}
                      icon={statusIcon}
                      title={view.detail}
                      className="m-draw-ai-channel"
                    >
                      <strong>{item.label}</strong>
                      <span className={`${status && view.ready ? "m-mono " : ""}m-draw-ai-channel-val`}>{status ? view.text : "读取中…"}</span>
                    </Chip>
                  );
                }
                return (
                  <Chip
                    key={item.key}
                    id={`draw-ai-channel-${item.key}`}
                    data-channel-key={item.key}
                    data-channel-ready={view.ready ? "true" : "false"}
                    aria-expanded={expanded}
                    active={expanded}
                    tone={!expanded ? (view.ready ? "neutral" : "warn") : "neutral"}
                    icon={statusIcon}
                    title={`${view.detail}（点击原地调整）`}
                    disabled={running}
                    className="m-draw-ai-channel"
                    onClick={() => toggleChannelConfig(item.key)}
                  >
                    <strong>{item.label}</strong>
                    <span className={`${status && view.ready ? "m-mono " : ""}m-draw-ai-channel-val`}>{status ? view.text : "读取中…"}</span>
                    <ChevronDown
                      size={14}
                      aria-hidden="true"
                      className={`m-draw-ai-chev${expanded ? " is-open" : ""}`}
                    />
                  </Chip>
                );
              })}
            </div>
            {status && !canEditModels ? (
              <Warn tone="info" id="draw-ai-readonly-note" role="note">
                模型与密钥仅支持在电脑端主窗口修改。
              </Warn>
            ) : null}
          </div>

          {canEditModels && activeChannelMeta ? (
            <section id="draw-ai-inline-config" className="m-draw-ai-config" aria-label={activeChannelMeta.panelTitle}>
              <InlineSlotConfigurator
                key={activeConfigSlot}
                slotId={configSlotId}
                forEdit={editUsesDedicatedMode}
                compact
                disabled={!canEditModels}
                onDraftChange={handleModelDraftChange}
                runtimeBinding={configChannel?.binding_mode === "registry_ref" ? {
                  valid: configChannel.readiness === "ready",
                  reason: configChannel.reason,
                  provider_id: configChannel.provider_id,
                  model_id: activeConfigSlot === "draw_edit" ? undefined : configChannel.model,
                } : null}
                onChanged={() => {
                  void loadStatus();
                }}
              />
            </section>
          ) : null}
        </>
      ) : (
        <div className="m-draw-ai-form">
          {!readiness.ready && notReadyNotice ? (
            <Warn id="draw-ai-not-ready" role="note">
              {notReadyNotice}
            </Warn>
          ) : null}

          <div className="m-draw-ai-presets" role="radiogroup" aria-label="工艺预设">
            {DRAW_AI_PRESETS.map((p) => (
              <button
                key={p.id}
                type="button"
                role="radio"
                aria-checked={p.id === presetId}
                id={`draw-ai-preset-${p.id}`}
                data-draw-ai-preset={p.id}
                className={`m-draw-ai-preset${p.id === presetId ? " is-active" : ""}`}
                onClick={() => setPresetId(p.id)}
                disabled={running}
              >
                <AiStyleSample presetId={p.id} />
                <strong>{p.label}</strong>
              </button>
            ))}
          </div>

          <p className="m-draw-ai-style-hint" id="draw-ai-style-hint">
            {selectedHint}
          </p>

          <div className="m-draw-ai-inputs">
            <Field
              id="draw-ai-prompt"
              type="textarea"
              rows={2}
              label="想要什么图案"
              maxLength={DRAW_AI_PROMPT_MAX}
              value={prompt}
              placeholder="例如：一只坐着的柴犬，侧面"
              onChange={setPrompt}
              disabled={running}
            />

            <Field
              id="draw-ai-long-side"
              type="number"
              label="图案大小（长边）"
              unit="mm"
              hint="不超过幅面短边的 80%"
              min={5}
              max={1000}
              value={longSide}
              onChange={setLongSide}
              disabled={running}
            />
          </div>

          {presetId === "line_art" ? (
            <Check
              id="draw-ai-centerline"
              checked={centerline}
              onChange={setCenterline}
              disabled={running}
              label="转成单线矢量（放线条雕刻层，沿线条中间刻一遍，不会刻成双线）"
            />
          ) : null}

          {results.length ? (
            <div className="m-draw-ai-results" id="draw-ai-results">
              {results.map((item) => {
                const p = drawAiPreset(item.result.preset);
                const canReprocess = item.result.output.kind === "bitmap" && Boolean(item.result.output.original_data_url);
                const displaySize = item.result.output.kind === "bitmap" ? drawAiBitmapSizeMm(item.result) : item.result.size;
                return (
                  <figure key={item.id} className="m-draw-ai-result" data-result-id={item.id}>
                    {item.preview.src ? (
                      <img src={item.preview.src} alt={`${p.label} 生成结果`} />
                    ) : (
                      <p className="m-draw-ai-muted">SVG 无法使用：{item.preview.error}</p>
                    )}
                    <figcaption>
                      {p.label} · {DRAW_AI_LAYER_LABELS[item.result.layer]}层 · {Number(displaySize.width_mm).toFixed(0)}×{Number(displaySize.height_mm).toFixed(0)} mm
                    </figcaption>
                    {canReprocess ? (
                      <Range
                        label="黑白阈值"
                        valueText={String(item.threshold)}
                        data-draw-ai-threshold="true"
                        min={1}
                        max={254}
                        value={item.threshold}
                        onChange={(val) => reprocess(item, val)}
                      />
                    ) : null}
                    <Button
                      size="sm"
                      variant="sec"
                      data-draw-ai-place="true"
                      disabled={Boolean(placing) || !item.preview.src || Boolean(item.pending)}
                      onClick={() => void place(item)}
                    >
                      {placing === item.id ? "放置中…" : item.pending ? "重新处理中…" : "放到画布"}
                    </Button>
                  </figure>
                );
              })}
            </div>
          ) : null}

          {message ? (
            <p className="m-draw-ai-message" id="draw-ai-message" role="status">
              {message}
            </p>
          ) : null}
        </div>
      )}
    </Sheet>
  );
}
