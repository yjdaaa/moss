import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, Cpu, Download, SlidersHorizontal } from "lucide-react";
import { showAlert, showConfirm } from "../../appDialog.js";
import { openKeyManagerDrawer } from "../../aiRegistryStore.js";
import { voiceApi } from "../../voiceApi.js";
import {
  builtinSectionSourceView,
  canonicalLocalJevModel,
  displayedCloudTarget,
  formatBytes,
  isJevUnfinishedHoldSupported,
  jevFeedbackView,
  localModelView,
  localSettingsForm,
  savedNoteText,
  voiceErrorText,
} from "../../voiceState.js";
import { InlineSlotConfigurator } from "../ai/InlineSlotConfigurator.jsx";
import { VoiceGroup, focusVoiceGroup } from "../VoiceLayout.jsx";
import { AdvancedFold } from "./AdvancedFold.jsx";
import { FEEDBACK_IDLE_TEXT, voiceIdleReason, focusJevSwitch, restartEffect } from "./shared.js";
import { applyBuiltinSources } from "./sourceSwitch.js";

export function BuiltinJevGroup({ builtin }) {
  const { status, setStatus, refresh } = builtin;
  const sectionBusy = Boolean(builtin.busy);
  const [detailPending, setDetailPending] = useState({});
  const [detailResult, setDetailResult] = useState(null);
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

  const detailSettings = { ...localSettingsForm(status?.local?.settings), ...detailPending };
  const unfinishedHoldSupported = isJevUnfinishedHoldSupported(detailSettings, status);
  const localJevModels = useMemo(() => {
    const all = Array.isArray(status?.local?.models) ? status.local.models : [];
    return all
      .filter((m) => m && m.kind === "jev")
      .sort((a, b) => Number(Boolean(b.installed)) - Number(Boolean(a.installed)));
  }, [status?.local?.models]);

  const applyDetail = async (key, value) => {
    builtin.setBusy(`local-save-jev-${key}`);
    setDetailResult(null);
    setDetailPending((prev) => ({ ...prev, [key]: value }));
    try {
      const storedModel = localSettingsForm(status?.local?.settings).jev_model || status?.jev?.model;
      if (key === "jev_filter_enabled" && value === true && !canonicalLocalJevModel(storedModel)) {
        const target = displayedCloudTarget("jev", status);
        if (!target) {
          setDetailResult({ ok: false, text: "请在下方直接选择云端服务商与模型。" });
          return;
        }
        const result = await applyBuiltinSources(builtin, [{ section: "jev", source: "cloud", target }]);
        setDetailResult(result.ok
          ? { ok: true, text: savedNoteText("Jev 设置", result.text) }
          : { ok: false, text: result.changed ? result.text : `保存失败：${result.text}` });
        return;
      }
      const next = await voiceApi.localSave({ [key]: value });
      setStatus(next);
      setDetailResult({ ok: true, text: savedNoteText("Jev 设置", restartEffect(next)) });
    } catch (error) {
      setDetailResult({ ok: false, text: `保存失败：${voiceErrorText(error)}` });
    } finally {
      setDetailPending((prev) => {
        const rest = { ...prev };
        delete rest[key];
        return rest;
      });
      builtin.setBusy("");
    }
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

  const activeLocalId = canonicalLocalJevModel(detailSettings.jev_model || status?.jev?.model);
  const cleanSummary = `语音 ${view.activeText} · 加工反馈${status.jev?.feedback_enabled ? "开" : "关"}`;
  const anyDraftDirty = jevDraftDirty || feedbackDraftDirty;
  const jevRuntimeOverride = useMemo(() => {
    if (!enabled) {
      return {
        active: true,
        text: "语音前置粗筛没开启",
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
          <label className="voice-check">
            <input
              type="checkbox"
              id="voice-builtin-jev-filter-enabled"
              disabled={sectionBusy}
              checked={detailPending.jev_filter_enabled ?? enabled}
              onChange={(e) => void applyDetail("jev_filter_enabled", e.target.checked)}
            />
            语音前置粗筛
          </label>
          <button type="button" className="voice-link-btn" onClick={focusJevSwitch} id="voice-builtin-jev-goto-switch">
            选择语音模型
          </button>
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
              checked={detailPending.jev_feedback_enabled ?? Boolean(status.jev?.feedback_enabled)}
              onChange={(e) => void applyDetail("jev_feedback_enabled", e.target.checked)}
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

      {detailResult && (
        <span className={detailResult.ok ? "voice-ok" : "voice-bad"} role={detailResult.ok ? "status" : "alert"} id="voice-jev-detail-result">
          {detailResult.text}
        </span>
      )}

      <AdvancedFold id="voice-builtin-jev-details" label="Jev 细项" hint="勾选后立即生效，不用点保存">
        {enabled ? (
          <div className="voice-stack" id="voice-jev-suboptions">
            {unfinishedHoldSupported && (
              <label className="voice-check voice-wide">
                <input
                  type="checkbox"
                  checked={detailSettings.jev_unfinished_hold}
                  disabled={sectionBusy}
                  onChange={(e) => void applyDetail("jev_unfinished_hold", e.target.checked)}
                  id="voice-jev-unfinished"
                />
                <span title="停顿想词时单次最多多等 1.2 秒，并提前缓存本句路由。">半截话不抢话</span>
              </label>
            )}
            <label className="voice-check voice-wide">
              <input
                type="checkbox"
                checked={detailSettings.read_only_shortcuts && detailSettings.jev_fast_route}
                disabled={sectionBusy || !detailSettings.read_only_shortcuts}
                onChange={(e) => void applyDetail("jev_fast_route", e.target.checked)}
                id="voice-jev-fast-route"
              />
              <span>口语问状态也直接回答{detailSettings.read_only_shortcuts ? "" : "（需先在“对话体验”里开启快捷查询）"}</span>
            </label>
            <label className="voice-check voice-wide">
              <input
                type="checkbox"
                checked={detailSettings.jev_tool_prune}
                disabled={sectionBusy}
                onChange={(e) => void applyDetail("jev_tool_prune", e.target.checked)}
                id="voice-jev-tool-prune"
              />
              <span title="内置与扩展工具收拢为 6 个工具组按需挂载；日常闲聊不带工具进大模型，缩短首字延迟。">只给大模型带用得上的工具</span>
            </label>
            <label className="voice-check voice-wide">
              <input
                type="checkbox"
                checked={detailSettings.jev_memory_filter}
                disabled={sectionBusy}
                onChange={(e) => void applyDetail("jev_memory_filter", e.target.checked)}
                id="voice-jev-memory-filter"
              />
              <span>剔除字面相近但无关的长期记忆</span>
            </label>
          </div>
        ) : (
          <p className="voice-muted" id="voice-jev-off-note">在本页顶部「对话流程（5 步）」第 3 步开启 Jev 后，这里会出现它的细项。</p>
        )}
      </AdvancedFold>
    </VoiceGroup>
  );
}
