import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, Cpu, Download, SlidersHorizontal } from "lucide-react";
import { showAlert, showConfirm } from "../../../ui/appDialog.js";
import { openKeyManagerDrawer } from "../../../shared/ai/aiRegistryStore.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import {
  builtinSectionSourceView,
  canonicalLocalJevModel,
  formatBytes,
  jevFeedbackView,
  localModelView,
  localSettingsForm,
  savedNoteText,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";
import { InlineSlotConfigurator } from "../../../components/ai/InlineSlotConfigurator.jsx";
import { VoiceGroup, focusVoiceGroup } from "../../../components/VoiceLayout.jsx";
import { FEEDBACK_IDLE_TEXT, voiceIdleReason, restartEffect } from "./shared.js";
import { applyBuiltinSources } from "./sourceSwitch.js";

export function BuiltinJevGroup({ builtin }) {
  const { status, setStatus, refresh } = builtin;
  const sectionBusy = Boolean(builtin.busy);
  const [feedbackPending, setFeedbackPending] = useState(null);
  const [saveResult, setSaveResult] = useState(null);
  const view = builtinSectionSourceView("jev", status);
  const feedback = jevFeedbackView(status);
  const enabled = view.source !== "off";
  const isLocalActive = view.localOn;
  const [feedbackConfigOpen, setFeedbackConfigOpen] = useState(
    () => Boolean(status.jev?.feedback_enabled && !feedback.ready),
  );
  const [jevDraftDirty, setJevDraftDirty] = useState(false);
  const [feedbackDraftDirty, setFeedbackDraftDirty] = useState(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!feedbackConfigOpen) setFeedbackDraftDirty(false);
  }, [feedbackConfigOpen]);

  const handleJevDraftChange = useCallback((draft) => {
    setJevDraftDirty(Boolean(draft?.dirty));
  }, []);

  const handleFeedbackDraftChange = useCallback((draft) => {
    setFeedbackDraftDirty(Boolean(draft?.dirty));
  }, []);

  const requestToggleFeedbackConfig = () => {
    if (!feedbackConfigOpen) {
      setFeedbackConfigOpen(true);
      return;
    }
    if (!feedbackDraftDirty) {
      setFeedbackConfigOpen(false);
      return;
    }
    void (async () => {
      const ok = await showConfirm(
        "加工反馈模型有尚未确认的选择，收起配置区会放弃该选择，确定继续吗？",
        {
          title: "放弃未确认的选择",
          tone: "warning",
          confirmText: "放弃并收起",
          cancelText: "留在这里",
          defaultFocus: "cancel",
        },
      );
      if (!ok || !mountedRef.current) return;
      setFeedbackDraftDirty(false);
      setFeedbackConfigOpen(false);
    })();
  };

  const localJevModels = useMemo(() => {
    const all = Array.isArray(status?.local?.models) ? status.local.models : [];
    return all
      .filter((m) => m && m.kind === "jev")
      .sort((a, b) => Number(Boolean(b.installed)) - Number(Boolean(a.installed)));
  }, [status?.local?.models]);

  const saveJev = async (patch) => {
    builtin.setBusy("local-save-jev");
    setSaveResult(null);
    try {
      const next = await voiceApi.localSave(patch);
      setStatus(next);
      setSaveResult({ ok: true, text: savedNoteText("Jev 设置", restartEffect(next)) });
    } catch (error) {
      setSaveResult({ ok: false, text: `保存失败：${voiceErrorText(error)}` });
    } finally {
      builtin.setBusy("");
    }
  };

  const toggleFeedback = async (on) => {
    setFeedbackPending(on);
    await saveJev({ jev_feedback_enabled: on });
    setFeedbackPending(null);
  };

  const switchLocalJev = async (modelId) => {
    const result = await applyBuiltinSources(builtin, [{ section: "jev", source: `local:${modelId}` }]);
    const item = localJevModels.find((m) => m.id === modelId);
    return result.ok
      ? { ok: true, text: `已换成本地决策模型「${item?.label || modelId}」 · ${result.text}` }
      : { ok: false, text: `没切换成功：${result.text}` };
  };

  const downloadJevModel = async (model) => {
    builtin.setBusy(`local-dl-${model.id}`);
    try {
      const next = await voiceApi.localDownload(model.id);
      if (next) setStatus(next);
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: `下载 ${model.label} 失败`, tone: "error" });
    } finally {
      builtin.setBusy("");
    }
  };

  const activeLocalId = canonicalLocalJevModel(localSettingsForm(status?.local?.settings).jev_model || status?.jev?.model);
  const cleanSummary = `语音 ${view.activeText} · 加工反馈${status.jev?.feedback_enabled ? "开" : "关"}`;
  const anyDraftDirty = jevDraftDirty || feedbackDraftDirty;
  const jevRuntimeOverride = useMemo(() => {
    if (!enabled) {
      return {
        active: true,
        text: "语音前置粗筛没开启，选一家使用就会开启",
        canSwitchToCloud: true,
        impact: "选用后会同时开启语音前置粗筛",
      };
    }
    if (!isLocalActive) return null;
    return {
      active: true,
      text: `${status.running ? "当前实际用" : "当前选的是"}本地决策模型（${view.selectedLocalModel?.label || activeLocalId}）`,
      canSwitchToCloud: true,
    };
  }, [enabled, isLocalActive, view.selectedLocalModel?.label, activeLocalId, status.running]);

  const renderLocalJev = ({ applySource, busy, stateLabel }) => (
    <div className="voice-stack" id="voice-jev-local-pane">
      {localJevModels.length > 0 ? (
        <div className="voice-local-pick-list" role="radiogroup" aria-label="本地 Jev 决策模型">
          {localJevModels.map((model) => {
            const mv = localModelView(model);
            const chosen = Boolean(enabled && isLocalActive && activeLocalId === model.id);
            const canPick = Boolean(model.installed && !model.runtime_missing && !busy);
            return (
              <div
                key={model.id}
                className={`voice-local-pick-row${chosen ? " is-selected" : ""}`}
                data-local-jev={model.id}
              >
                <button
                  type="button"
                  role="radio"
                  aria-checked={chosen}
                  className="voice-local-pick-btn"
                  disabled={!canPick}
                  onClick={() => void applySource(() => switchLocalJev(model.id))}
                >
                  <span className="voice-local-pick-radio" aria-hidden="true">
                    <Check size={10} strokeWidth={3} />
                  </span>
                  <span className="voice-local-pick-tx">
                    <span className="voice-local-pick-name">
                      <b>{model.label}</b>
                      <span className="ob-pill ob-pill--info voice-tag">
                        {model.id === "laya_multilingual" ? "需 Python 环境" : "免 Python"}
                      </span>
                    </span>
                    {model.note && <small className="voice-muted">{model.note}</small>}
                  </span>
                </button>
                <span className="mono voice-local-pick-size">{formatBytes(model.size)}</span>
                <span className="voice-local-pick-ops">
                  {chosen ? (
                    <span className="voice-inuse-pill">{stateLabel}</span>
                  ) : model.installed && !model.runtime_missing ? (
                    <span className="voice-muted">已安装</span>
                  ) : mv.canCancel ? (
                    <span className="voice-muted">{mv.text}</span>
                  ) : (
                    <button
                      type="button"
                      className="btn btn-primary btn-sm"
                      disabled={sectionBusy}
                      onClick={() => void downloadJevModel(model)}
                    >
                      <Download size={12} aria-hidden="true" /> 下载
                    </button>
                  )}
                </span>
              </div>
            );
          })}
        </div>
      ) : (
        <p className="voice-muted">在下方「本地模型与磁盘」中下载 OneJev 或 Laya 后即可离线使用，免密钥。</p>
      )}
      <div className="voice-inline">
        {status?.local?.onejev_env?.summary && (
          <span className="voice-muted">{status.local.onejev_env.summary}</span>
        )}
        <button
          type="button"
          className="voice-link-btn"
          onClick={() => focusVoiceGroup("local-models", "voice-group-local-models")}
        >
          去本地模型管理
        </button>
      </div>
    </div>
  );

  const localJevId = view.installedLocalModel?.id;
  const jevLocalSources = [{
    id: "local",
    name: "本地 OneJev / Laya",
    Icon: Cpu,
    sub: [
      (isLocalActive ? view.selectedLocalModel : view.installedLocalModel)?.label,
      `已装 ${localJevModels.filter((m) => m.installed && !m.runtime_missing).length} 个`,
      "免密钥",
    ].filter(Boolean).join(" · "),
    warn: isLocalActive && !view.localReady,
    problem: isLocalActive && !view.localReady ? "未就绪" : "",
    active: isLocalActive,
    onUse: localJevId ? () => switchLocalJev(localJevId) : undefined,
    renderDetail: renderLocalJev,
  }];

  return (
    <VoiceGroup id="builtin-model-jev" title="Jev 前置粗筛与加工反馈" persistFold={false} summary={cleanSummary} dirty={anyDraftDirty}>
      {/* 分区 1：语音前置粗筛（本地 OneJev/Laya ↔ 云端 voice_jev） */}
      <div className="voice-jev-block" id="voice-builtin-jev-voice-block">
        <div className="voice-inline" id="voice-builtin-jev-voice-state">
          <b>语音前置粗筛</b>
          <span className="voice-muted">先用小模型判断意图，回答更快、少抢话</span>
          {enabled && (
            <button
              type="button"
              className="voice-link-btn voice-push"
              id="voice-builtin-jev-filter-off"
              disabled={sectionBusy}
              onClick={() => void saveJev({ jev_filter_enabled: false })}
            >
              关闭粗筛
            </button>
          )}
        </div>

        <div className="voice-inline-slot-wrap">
          <InlineSlotConfigurator
            slotId="voice_jev"
            compact
            localSources={jevLocalSources}
            onChanged={() => void refresh?.()}
            onOpenKeyManager={() => openKeyManagerDrawer()}
            onDraftChange={handleJevDraftChange}
            runtimeOverride={jevRuntimeOverride}
            onSwitchToCloud={(target) => applyBuiltinSources(builtin, [{ section: "jev", source: "cloud", target }])}
            idleReason={voiceIdleReason(status)}
            externalBusy={sectionBusy}
            onBusyChange={(on) => builtin.setBusy(on ? "slot-jev" : "")}
            runtimeBinding={status.registry_bindings?.voice_jev}
            runtimeSync={status.voice_sync}
          />
        </div>
      </div>

      {/* 分区 2：加工反馈判断（laser_feedback 原地配置） */}
      <div className="voice-jev-block voice-jev-feedback-block" id="voice-builtin-jev-feedback-block">
        <div className="voice-inline">
          <label className="voice-check">
            <input
              type="checkbox"
              id="voice-builtin-jev-feedback-enabled"
              disabled={sectionBusy}
              checked={feedbackPending ?? Boolean(status.jev?.feedback_enabled)}
              onChange={(e) => void toggleFeedback(e.target.checked)}
            />
            加工反馈判断
          </label>
          <span className="voice-muted" id="voice-builtin-jev-feedback-note">
            {[feedback.model, feedback.ready ? "已就绪" : feedback.reason || "未配置"].filter(Boolean).join(" · ")}
          </span>
          <button
            type="button"
            className="voice-link-btn voice-push"
            id="voice-jev-feedback-config-toggle"
            aria-expanded={feedbackConfigOpen}
            onClick={requestToggleFeedbackConfig}
          >
            <SlidersHorizontal size={12} aria-hidden="true" />
            {feedbackConfigOpen ? "收起模型配置" : "配置加工反馈模型"}
          </button>
        </div>
        {feedbackConfigOpen && (
          <div className="voice-inline-slot-wrap" id="voice-jev-feedback-slot-wrap">
            <InlineSlotConfigurator
              slotId="laser_feedback"
              compact
              onChanged={() => void refresh?.()}
              onOpenKeyManager={() => openKeyManagerDrawer()}
              onDraftChange={handleFeedbackDraftChange}
              idleReason={status.jev?.feedback_enabled ? "" : FEEDBACK_IDLE_TEXT}
              runtimeBinding={status.jev?.feedback_enabled ? { valid: feedback.ready, reason: feedback.reason, model_id: feedback.ready && feedback.model } : null}
              externalBusy={sectionBusy}
              onBusyChange={(on) => builtin.setBusy(on ? "slot-laser-feedback" : "")}
            />
          </div>
        )}
      </div>

      {saveResult && (
        <span className={saveResult.ok ? "voice-ok" : "voice-bad"} role={saveResult.ok ? "status" : "alert"} id="voice-jev-save-result">
          {saveResult.text}
        </span>
      )}
    </VoiceGroup>
  );
}
