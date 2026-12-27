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
  drawAiReadiness,
} from "./drawAiGenerate.js";
import { useDrawAiGenerate } from "./useDrawAiGenerate.js";
import { InlineSlotConfigurator } from "../../shared/ai/components/InlineSlotConfigurator.jsx";

const EMPTY_MODEL_DRAFT = Object.freeze({
  dirty: false,
  providerId: "",
  providerName: "",
  modelId: "",
  label: "",
});

const CHANNEL_ITEMS = Object.freeze([
  { key: "draw_image", label: "生图", panelTitle: "配置生图模型" },
  { key: "draw_edit", label: "改图", panelTitle: "配置参考改图模型" },
  { key: "draw_text", label: "文字", panelTitle: "配置文字与矢量模型" },
]);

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
 * 创作画板「AI 生图」弹层（DA-09b）：
 * 顶部紧凑展示「生图 / 改图 / 文字」当前模型状态条，点一下原地展开 InlineSlotConfigurator 选型；
 * `active` 为假表示用户在别的页面，弹层只隐藏不卸载，填写与进行中的生成都保留；
 * 黑白预设支持本地阈值滑块重调（/api/draw/local-op，不再次调用云端模型）。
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
      if (canEditModelsRef.current) setActiveConfigSlot(slot);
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
      setActiveConfigSlot("");
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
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
    if (!open || !activeConfigSlot) {
      setPendingModelDraft(EMPTY_MODEL_DRAFT);
    }
  }, [open, activeConfigSlot]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  if (!open) return null;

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
      onClose?.();
    })();
  };

  const showForm = !(canEditModels && activeChannelMeta);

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
          {running ? (
            <Button id="draw-ai-cancel" variant="sec" onClick={cancel}>
              取消
            </Button>
          ) : null}
          <Button id="draw-ai-generate" variant="pri" busy={running} onClick={generate} disabled={running || !status}>
            {running ? "生成中…" : results.length ? "再来一张" : "生成"}
          </Button>
        </>
      ) : null}
    >
      <div className="m-draw-ai-model-bar" id="draw-ai-model-bar">
        <div className="m-draw-ai-channels" role="group" aria-label="当前模型状态">
          {CHANNEL_ITEMS.map((item) => {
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
                  <span className="m-mono m-draw-ai-channel-val">{status ? view.text : "读取中…"}</span>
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
                <span className="m-mono m-draw-ai-channel-val">{status ? view.text : "读取中…"}</span>
                <ChevronDown
                  size={14}
                  aria-hidden="true"
                  className={`m-draw-ai-chev${expanded ? " is-open" : ""}`}
                />
              </Chip>
            );
          })}
        </div>
        {canEditModels && activeChannelMeta ? (
          <div className="m-draw-ai-back-row">
            <Button id="draw-ai-config-collapse" size="sm" variant="sec" onClick={collapseChannelConfig}>
              回到画图
            </Button>
          </div>
        ) : null}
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
      ) : (
        <div className="m-draw-ai-form">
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
                <strong>{p.label}</strong>
                <span>{p.hint}</span>
                <em>{DRAW_AI_LAYER_LABELS[p.layer]}层</em>
              </button>
            ))}
          </div>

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
            label="落画布长边"
            unit="mm"
            hint="不超过幅面短边的 80%"
            min={5}
            max={1000}
            value={longSide}
            onChange={setLongSide}
            disabled={running}
          />

          {presetId === "line_art" ? (
            <Check
              id="draw-ai-centerline"
              checked={centerline}
              onChange={setCenterline}
              disabled={running}
              label="转成单线矢量（放线条雕刻层，沿线条中间刻一遍，不会刻成双线）"
            />
          ) : null}

          {readiness.ready ? (
            <p className="m-draw-ai-muted">描述会发送给绑定的模型，可能产生费用。</p>
          ) : notReadyNotice ? (
            <Warn id="draw-ai-not-ready" role="note">{notReadyNotice}</Warn>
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
