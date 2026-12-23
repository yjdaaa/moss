import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, Cloud, Cpu, Download, SlidersHorizontal } from "lucide-react";
import { showAlert, showConfirm } from "../../appDialog.js";
import { openKeyManagerDrawer } from "../../aiRegistryStore.js";
import { voiceApi } from "../../voiceApi.js";
import {
  builtinSectionSourceView,
  builtinSourceSwitchPatch,
  canonicalLocalJevModel,
  formatBytes,
  isJevUnfinishedHoldSupported,
  jevFeedbackView,
  localModelView,
  localSettingsForm,
  savedNoteText,
  voiceBindingReady,
  voiceErrorText,
} from "../../voiceState.js";
import { InlineSlotConfigurator } from "../ai/InlineSlotConfigurator.jsx";
import { VoiceGroup, focusVoiceGroup } from "../VoiceLayout.jsx";
import { AdvancedFold } from "./AdvancedFold.jsx";
import { VoiceBinding } from "./BuiltinModelGroup.jsx";
import { focusJevSwitch, restartEffect } from "./shared.js";

export function BuiltinJevGroup({ builtin }) {
  const { status, setStatus, refresh } = builtin;
  const sectionBusy = Boolean(builtin.busy);
  const [detailPending, setDetailPending] = useState({});
  const [detailResult, setDetailResult] = useState(null);
  const view = builtinSectionSourceView("jev", status);
  const feedback = jevFeedbackView(status);
  const enabled = view.source !== "off";
  const isLocalActive = view.localOn;
  const [jevTab, setJevTab] = useState(() => (isLocalActive ? "local" : "cloud"));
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
    if (jevTab !== "cloud") setJevDraftDirty(false);
  }, [jevTab]);

  useEffect(() => {
    if (!feedbackConfigOpen) setFeedbackDraftDirty(false);
  }, [feedbackConfigOpen]);

  const handleJevDraftChange = useCallback((draft) => {
    setJevDraftDirty(Boolean(draft?.dirty));
  }, []);

  const handleFeedbackDraftChange = useCallback((draft) => {
    setFeedbackDraftDirty(Boolean(draft?.dirty));
  }, []);

  const requestJevTabSwitch = (nextTab) => {
    if (nextTab === jevTab) return;
    if (!(jevTab === "cloud" && jevDraftDirty)) {
      setJevTab(nextTab);
      return;
    }
    void (async () => {
      const ok = await showConfirm(
        "有尚未确认的云端 Jev 模型切换，切换页签会放弃该选择，确定继续吗？",
        {
          title: "放弃未确认的选择",
          tone: "warning",
          confirmText: "放弃并切换",
          cancelText: "留在这里",
          defaultFocus: "cancel",
        },
      );
      if (!ok || !mountedRef.current) return;
      setJevDraftDirty(false);
      setJevTab(nextTab);
    })();
  };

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
  const cloudReady = voiceBindingReady(status.registry_bindings?.voice_jev);

  const applyDetail = async (key, value) => {
    builtin.setBusy(`local-save-jev-${key}`);
    setDetailResult(null);
    setDetailPending((prev) => ({ ...prev, [key]: value }));
    try {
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
    if (sectionBusy) return;
    const patch = builtinSourceSwitchPatch(status, "jev", `local:${modelId}`);
    if (!patch) return;
    builtin.setBusy(`local-save-jev-model-${modelId}`);
    setDetailResult(null);
    try {
      const next = await voiceApi.localSave(patch);
      setStatus(next);
      const item = localJevModels.find((m) => m.id === modelId);
      setDetailResult({
        ok: true,
        text: `已切换为本地决策模型「${item?.label || modelId}」 · ${restartEffect(next)}`,
      });
    } catch (error) {
      setDetailResult({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      builtin.setBusy("");
    }
  };

  const switchCloudJev = async () => {
    if (sectionBusy || !cloudReady) return;
    const patch = builtinSourceSwitchPatch(status, "jev", "cloud");
    if (!patch) return;
    builtin.setBusy("local-save-jev-cloud");
    setDetailResult(null);
    try {
      const next = await voiceApi.localSave(patch);
      setStatus(next);
      setDetailResult({ ok: true, text: `已切换为云端 Jev · ${restartEffect(next)}` });
    } catch (error) {
      setDetailResult({ ok: false, text: `切换失败：${voiceErrorText(error)}` });
    } finally {
      builtin.setBusy("");
    }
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
  const jevBinding = status.registry_bindings?.voice_jev;
  const switchingToCloud = builtin.busy === "local-save-jev-cloud";
  const cloudSwitchDisabledReason = cloudReady
    ? ""
    : jevBinding?.binding_mode === "registry_ref" && jevBinding.reason
      ? `云端 Jev 暂不可用（${jevBinding.reason}），请先在下方修复后再切换`
      : "请先在下方选好并确认可用的云端 Jev 模型与密钥";
  const jevRuntimeOverride = useMemo(() => {
    if (!isLocalActive) return null;
    return {
      active: true,
      label: "本地决策模型",
      detail: view.selectedLocalModel?.label || "",
      canSwitchToCloud: true,
      switchDisabled: !cloudReady || (sectionBusy && !switchingToCloud),
      switchDisabledReason: !cloudReady
        ? cloudSwitchDisabledReason
        : sectionBusy && !switchingToCloud
          ? "请等待当前操作完成后再切换"
          : "",
      switching: switchingToCloud,
    };
  }, [
    isLocalActive,
    view.selectedLocalModel?.label,
    cloudReady,
    cloudSwitchDisabledReason,
    sectionBusy,
    switchingToCloud,
  ]);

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

        <div className="voice-seg-tabs" role="tablist" aria-label="语音前置粗筛运行方式">
          <button
            type="button"
            role="tab"
            aria-selected={jevTab === "local"}
            className={`voice-seg-tab${jevTab === "local" ? " is-active" : ""}`}
            id="voice-jev-tab-local"
            onClick={() => requestJevTabSwitch("local")}
          >
            <Cpu size={13} aria-hidden="true" />
            <span>本地 OneJev / Laya</span>
            {enabled && isLocalActive && <small>在用</small>}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={jevTab === "cloud"}
            className={`voice-seg-tab${jevTab === "cloud" ? " is-active" : ""}`}
            id="voice-jev-tab-cloud"
            onClick={() => requestJevTabSwitch("cloud")}
          >
            <Cloud size={13} aria-hidden="true" />
            <span>云端服务商</span>
            {enabled && !isLocalActive && <small>在用</small>}
          </button>
        </div>

        {jevTab === "local" ? (
          <div className="voice-stack" id="voice-jev-local-pane">
            {localJevModels.length > 0 ? (
              <div className="voice-local-pick-list" role="radiogroup" aria-label="本地 Jev 决策模型">
                {localJevModels.map((model) => {
                  const mv = localModelView(model);
                  const chosen = Boolean(enabled && isLocalActive && activeLocalId === model.id);
                  const canPick = Boolean(model.installed && !model.runtime_missing && !sectionBusy);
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
                        onClick={() => void switchLocalJev(model.id)}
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
                          <span className="voice-inuse-pill">正在用</span>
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
        ) : (
          <div className="voice-stack" id="voice-jev-cloud-pane">
            {isLocalActive && !cloudReady && (
              <div className="voice-hint voice-inline" role="status">
                <span>当前语音粗筛正在使用本地模型。在下方选好并保存云端 Jev 后，可一键切到云端运行。</span>
              </div>
            )}
            <VoiceBinding section="jev" binding={status.registry_bindings?.voice_jev} />
            <div className="voice-inline-slot-wrap">
              <InlineSlotConfigurator
                slotId="voice_jev"
                compact
                onChanged={() => void refresh?.()}
                onOpenKeyManager={() => openKeyManagerDrawer()}
                onDraftChange={handleJevDraftChange}
                runtimeOverride={jevRuntimeOverride}
                onSwitchToCloud={isLocalActive ? switchCloudJev : undefined}
              />
            </div>
          </div>
        )}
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
