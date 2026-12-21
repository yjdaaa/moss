import React, { useState } from "react";
import { requestAiRegistryGoto } from "../../aiRegistryFocus.js";
import { voiceApi } from "../../voiceApi.js";
import { builtinSectionSourceView, isJevUnfinishedHoldSupported, jevFeedbackView, localSettingsForm, savedNoteText, voiceErrorText } from "../../voiceState.js";
import { VoiceGroup } from "../VoiceLayout.jsx";
import { AdvancedFold } from "./AdvancedFold.jsx";
import { VoiceBinding } from "./BuiltinModelGroup.jsx";
import { focusJevSwitch, restartEffect } from "./shared.js";

export function BuiltinJevGroup({ builtin }) {
  const { status, setStatus } = builtin;
  const sectionBusy = Boolean(builtin.busy);
  const [detailPending, setDetailPending] = useState({});
  const [detailResult, setDetailResult] = useState(null);
  const view = builtinSectionSourceView("jev", status);
  const feedback = jevFeedbackView(status);
  const enabled = view.source !== "off";
  const detailSettings = { ...localSettingsForm(status?.local?.settings), ...detailPending };
  const unfinishedHoldSupported = isJevUnfinishedHoldSupported(detailSettings, status);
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

  return (
    <VoiceGroup id="builtin-model-jev" title="Jev 前置粗筛与加工反馈" persistFold={false}
      summary={`语音 ${view.activeText} · 加工反馈${status.jev?.feedback_enabled ? "开" : "关"}`}>
      <div className="voice-inline" id="voice-builtin-jev-voice-state">
        <label className="voice-check">
          <input type="checkbox" id="voice-builtin-jev-filter-enabled" disabled={sectionBusy}
            checked={detailPending.jev_filter_enabled ?? enabled}
            onChange={(e) => void applyDetail("jev_filter_enabled", e.target.checked)} />
          语音前置粗筛
        </label>
        <button type="button" className="voice-link-btn" onClick={focusJevSwitch} id="voice-builtin-jev-goto-switch">选择语音模型</button>
      </div>
      <VoiceBinding section="jev" binding={status.registry_bindings?.voice_jev} />
      <div className="voice-inline">
        <label className="voice-check">
          <input type="checkbox" id="voice-builtin-jev-feedback-enabled" disabled={sectionBusy}
            checked={detailPending.jev_feedback_enabled ?? Boolean(status.jev?.feedback_enabled)}
            onChange={(e) => void applyDetail("jev_feedback_enabled", e.target.checked)} />
          加工反馈判断
        </label>
        <span className="voice-muted" id="voice-builtin-jev-feedback-note">
          {[feedback.model, feedback.ready ? "已就绪" : feedback.reason || "未配置"].filter(Boolean).join(" · ")}
        </span>
        <button type="button" className="voice-link-btn" id="voice-registry-goto-feedback"
          onClick={() => requestAiRegistryGoto({ slot: "laser_feedback", view: "slots" })}>去账本绑定加工反馈</button>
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
          <p className="voice-muted" id="voice-jev-off-note">在本页顶部链路栏第 3 栏开启 Jev 后，这里会出现它的细项。</p>
        )}
      </AdvancedFold>
    </VoiceGroup>
  );
}
